//! The tables of identity. They live in the database of each app, so a right and the write it
//! allows are in one commit. No access reaches them: none has a feature or is part of a task.
use crate::{access::RECEIPT, jobs::JOB};
use platform_store::{Column, Index, Kind, Space, Table};

const ID: &[Column] = &[Column::new("id", Kind::Text)];
const DIGEST: &[Column] = &[Column::new("digest", Kind::Text)];
const UNTIL: Column = Column::new("until", Kind::Deadline);

/// The space of rows that belong to no person or team. Ids are random, so none has this name.
pub(crate) fn shared() -> Space {
    Space::new("identity")
}

/// The data key of a space, wrapped with a deployment key.
pub static DATA_KEY: Table = Table::new(
    "data_key",
    ID,
    &[Column::new("wrapped", Kind::Blob)],
    &[],
    &[],
);
/// Who a subject of the issuer is. The key is a keyed tag, because the subject is personal data.
pub static SUBJECT: Table = Table::new(
    "subject",
    &[Column::new("tag", Kind::Text)],
    &[Column::new("person", Kind::Text)],
    &[],
    &[],
);
/// Changes only with the rights of the person, because every commit of the person checks its version.
pub static PERSON: Table = Table::new(
    "person",
    ID,
    &[
        Column::new("active", Kind::Int),
        Column::new("administrator", Kind::Int),
    ],
    &[],
    &[],
);
pub static TEAM: Table = Table::new("team", ID, &[], &[], &[]);
/// In the space of the person. A row stays when the person leaves, so its version never repeats.
pub static MEMBER: Table = Table::new(
    "member",
    &[Column::new("team", Kind::Text)],
    &[Column::new("member", Kind::Int)],
    &[],
    &[],
);
/// What a space may do. A feature without a row is not allowed.
pub static POLICY: Table = Table::new(
    "policy",
    &[Column::new("feature", Kind::Text)],
    &[Column::new("allowed", Kind::Int)],
    &[],
    &[],
);
/// How a person may sign in. Every new device and every code changes its version, so parallel
/// registrations see each other.
pub static SIGN_IN: Table = Table::new(
    "sign_in",
    ID,
    &[
        // A device was lost: the issuer alone opens nothing new.
        Column::new("guarded", Kind::Int),
        // Sessions of an older epoch are over.
        Column::new("epoch", Kind::Int),
        Column::nullable("approval", Kind::Text),
        Column::nullable("approval_until", Kind::Time),
        Column::nullable("recovery", Kind::Text),
    ],
    &[],
    &[],
);
pub static SESSION: Table = Table {
    indexes: &[Index {
        name: "session_until",
        columns: &["until"],
        present: None,
    }],
    ..Table::new(
        "session",
        DIGEST,
        &[Column::new("epoch", Kind::Int), UNTIL],
        &[],
        &[],
    )
};
pub static DEVICE: Table = Table {
    indexes: &[Index {
        name: "device_confirm_by",
        columns: &["confirm_by"],
        present: Some("confirm_by"),
    }],
    ..Table::new(
        "device",
        ID,
        &[
            Column::new("digest", Kind::Text),
            Column::new("name", Kind::Blob),
            Column::new("created", Kind::Time),
            // Empty once the device was used.
            Column::nullable("confirm_by", Kind::Time),
        ],
        &[],
        &[],
    )
};
/// A sign-in between the redirect to the issuer and the way back.
pub static FLOW: Table = Table {
    indexes: &[Index {
        name: "sign_in_flow_until",
        columns: &["until"],
        present: None,
    }],
    ..Table::new(
        "sign_in_flow",
        DIGEST,
        &[Column::nullable("approval", Kind::Text), UNTIL],
        &[],
        &[],
    )
};
pub static WINDOW: Table = Table {
    indexes: &[Index {
        name: "rate_window_until",
        columns: &["until"],
        present: None,
    }],
    ..Table::new(
        "rate_window",
        &[Column::new("tag", Kind::Text)],
        &[Column::new("used", Kind::Int), UNTIL],
        &[],
        &[],
    )
};
pub static AUDIT_HEAD: Table = Table::new(
    "audit_head",
    ID,
    &[Column::new("sealed", Kind::Blob)],
    &[],
    &[],
);
pub static AUDIT: Table = Table::new(
    "audit",
    &[Column::new("sequence", Kind::Int)],
    &[Column::new("sealed", Kind::Blob)],
    &[],
    &[],
);
static RECEIPTS: Table = RECEIPT;
static JOBS: Table = JOB;

/// Every table of this crate, for the schema of an app.
pub static ALL: [&Table; 15] = [
    &DATA_KEY,
    &SUBJECT,
    &PERSON,
    &TEAM,
    &MEMBER,
    &POLICY,
    &SIGN_IN,
    &SESSION,
    &DEVICE,
    &FLOW,
    &WINDOW,
    &AUDIT_HEAD,
    &AUDIT,
    &RECEIPTS,
    &JOBS,
];
