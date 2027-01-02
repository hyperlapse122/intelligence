"""Authenticated data envelopes for the trusted source runner."""

import fcntl
import os
import re
import stat
from contextlib import contextmanager

from cryptography.exceptions import InvalidTag
from cryptography.hazmat.primitives.ciphers.aead import AESGCM

MAGIC = b"IBF1"


@contextmanager
def feed_lock(directory, *, publish=False):
    """Lock the directory inode, which survives atomic file replacement."""
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX if publish else fcntl.LOCK_SH)
        yield
    finally:
        os.close(fd)


def key(config):
    encoded = os.environ[config["key_env"]]
    if not re.fullmatch(r"[0-9a-fA-F]{64}", encoded):
        raise ValueError("Expected a 32-byte hex key")
    return bytes.fromhex(encoded)


def seal(raw, key, aad):
    nonce = os.urandom(12)
    return MAGIC + nonce + AESGCM(key).encrypt(nonce, raw, MAGIC + aad)


def unseal(cipher, key, aad):
    if len(cipher) < 32 or not cipher.startswith(MAGIC):
        raise ValueError("Invalid encrypted envelope")
    try:
        return AESGCM(key).decrypt(cipher[4:16], cipher[16:], MAGIC + aad)
    except InvalidTag:
        raise ValueError("Envelope authentication failed") from None


def encode_feed(config, payload):
    import json

    raw = json.dumps(payload, ensure_ascii=False, allow_nan=False).encode()
    if len(raw) > 256 * 1024 * 1024:
        raise ValueError("Feed exceeds 256 MiB")
    return seal(raw, key(config), b"feed:v1")


def read_feed(config, path):
    import json

    # A feed is an atomically replaced regular file. A named pipe must
    # never block account activity while inspecting the evidence revision.
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NONBLOCK), "rb") as source:
        if not stat.S_ISREG(os.fstat(source.fileno()).st_mode):
            raise ValueError("Expected a regular feed file")
        return json.loads(unseal(source.read(), key(config), b"feed:v1"))
