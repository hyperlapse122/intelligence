import time
import unittest
from unittest.mock import patch
from urllib.parse import parse_qs, urlsplit
from uuid import uuid4

import identity
from joserfc import jwt
from joserfc.errors import JoseError
from joserfc.jwk import RSAKey


class IdentityTests(unittest.TestCase):
    def test_provider_roundtrip(self):
        key = RSAKey.generate_key(parameters={"kid": "test"})
        for provider in ("entra", "google"):
            with self.subTest(provider=provider):
                self.check_provider(key, provider)

    def check_provider(self, key, provider):
        tenant = str(uuid4())
        subject = str(uuid4())
        config = {
            provider: {
                "client_id": "orbit",
                "tenant": tenant,
                "domain": "example.com",
            }
        }
        url, flow = identity.begin(config, provider, "http://127.0.0.1:8765")
        params = parse_qs(urlsplit(url).query)
        self.assertEqual(params["code_challenge_method"], ["S256"])
        claims = {
            "iss": identity.metadata(provider, config[provider])[0],
            "tid": tenant,
            "aud": "orbit",
            "sub": subject,
            "oid": subject,
            "hd": "example.com",
            "iat": int(time.time()),
            "exp": int(time.time()) + 300,
            "nonce": flow[2],
        }
        with (
            patch("identity.requests.get") as get,
            patch.object(identity.OAuth2Session, "fetch_token") as fetch,
        ):
            get.return_value.json.return_value = {"keys": [key.as_dict(private=False)]}

            def finish(**updates):
                fetch.return_value = {
                    "access_token": "fixture",
                    "id_token": jwt.encode(
                        {"alg": "RS256", "kid": "test"},
                        {**claims, **updates},
                        key,
                    ),
                }
                return identity.finish(config, flow, provider, flow[1], "fixture")

            self.assertEqual(finish(), (provider, subject))
            self.assertEqual(fetch.call_args.kwargs["code_verifier"], flow[3])
            for changed in (
                {"aud": "wrong"},
                {"nonce": "wrong"},
                {"iss": "wrong"},
                {"exp": 0},
            ):
                with self.assertRaises(JoseError):
                    finish(**changed)
            with self.assertRaises(PermissionError):
                finish(tid=str(uuid4()), hd="other.example")
            with self.assertRaises(PermissionError):
                identity.finish(config, flow, provider, "wrong", "fixture")
