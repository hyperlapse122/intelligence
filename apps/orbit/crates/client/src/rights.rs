//! What a set of features lets the device keep.

use crate::{
    state::{Held, Replica, Rows},
    sync::Staged,
};
use orbit_rules::feature::allows_offline_search;
use orbit_types::{Collection, Feature, Row};
use std::collections::BTreeSet;

/// What [`Replica::keep_allowed`] took away.
pub(crate) struct Ended {
    /// The rows had a feature that is gone.
    pub feature: bool,
    pub index: bool,
    /// The number of edits that are gone.
    pub unsent: Option<usize>,
    pub answer: bool,
}

/// Goals need their own feature, and nothing stays without the right to read.
fn may_keep(row: &Row, features: &BTreeSet<Feature>) -> bool {
    features.contains(&Feature::Read)
        && (row.collection != Collection::Goals || features.contains(&Feature::Goals))
}

impl Replica {
    /// The only place that says which feature a part needs. It names every field of what it keeps
    /// in part, so that a new one has to be decided on here.
    pub(crate) fn keep_allowed(&mut self, features: &BTreeSet<Feature>) -> Ended {
        let Self {
            rows,
            index,
            unsent,
            answer,
            staged_rows,
            staged_index,
            // These hold no data of the space.
            epoch: _,
            online: _,
            is_evidence_open: _,
            round: _,
            next_call: _,
        } = self;
        let feature = rows
            .as_mut()
            .is_some_and(|rows| rows.keep_allowed(features));
        if let Some(Staged {
            upserts,
            reset: _,
            cursor: _,
            deleted: _,
            since: _,
            offline_seconds: _,
        }) = staged_rows
        {
            upserts.retain(|_, row| may_keep(row, features));
        }
        let mut index_ended = false;
        if !allows_offline_search(features) {
            *staged_index = None;
            index_ended = index.take().is_some();
        }
        // The answer may rest on what is gone.
        let answer_ended = feature && answer.take().is_some();
        let may_write = features.contains(&Feature::Goals);
        let unsent_ended = (!may_write && !unsent.is_empty()).then(|| {
            let edits = unsent.edits();
            *unsent = Held::default();
            edits
        });
        Ended {
            feature,
            index: index_ended,
            unsent: unsent_ended,
            answer: answer_ended,
        }
    }
}

impl Rows {
    /// Returns whether a feature ended.
    fn keep_allowed(&mut self, allowed: &BTreeSet<Feature>) -> bool {
        let Self {
            rows,
            features,
            draft,
            zone,
            targets,
            // What the server says about the access and the state of the space.
            validated: _,
            cursor: _,
            teams: _,
            limits: _,
            evidence: _,
            agenda_incomplete: _,
        } = self;
        let ends = |feature| features.contains(&feature) && !allowed.contains(&feature);
        rows.retain(|_, row| may_keep(row, allowed));
        if !allowed.contains(&Feature::Goals) {
            draft.text.clear();
        }
        if !allowed.contains(&Feature::Read) {
            *zone = None;
        }
        if !allowed.contains(&Feature::Read) || ends(Feature::External) {
            targets.clear();
        }
        let has_ended = !allowed.is_superset(features);
        features.retain(|feature| allowed.contains(feature));
        has_ended
    }
}
