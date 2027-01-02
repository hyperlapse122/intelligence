use orbit_types::{Feature, Space};
use std::collections::{BTreeMap, BTreeSet};

/// Settings of the operator, the person or the team. A missing name changes nothing.
pub type Switches = BTreeMap<Feature, bool>;

const KNOWLEDGE: [Feature; 7] = [
    Feature::Ask,
    Feature::Graph,
    Feature::Recommend,
    Feature::Feedback,
    Feature::Resolve,
    Feature::Memory,
    Feature::Audit,
];
const ADVANCED: [Feature; 5] = [
    Feature::Index,
    Feature::Reason,
    Feature::Consolidate,
    Feature::Learn,
    Feature::Goals,
];
const OFFLINE_SEARCH: [Feature; 5] = [
    Feature::Read,
    Feature::Ask,
    Feature::Graph,
    Feature::Index,
    Feature::Resolve,
];

/// A feature that any layer switches off stays off, whatever the other layers say.
pub fn enabled(space: &Space, layers: &[Switches]) -> BTreeSet<Feature> {
    let mut denied: BTreeSet<Feature> = layers
        .iter()
        .flatten()
        .filter(|(_, on)| !**on)
        .map(|(feature, _)| *feature)
        .collect();
    if matches!(space, Space::Team(_)) {
        denied.extend([Feature::Memory, Feature::External]);
    }
    if denied.contains(&Feature::Read) {
        denied.extend(KNOWLEDGE.into_iter().chain(ADVANCED));
    }
    if denied.contains(&Feature::Local) {
        denied.insert(Feature::Memory);
    }
    if denied.contains(&Feature::Feedback) {
        denied.insert(Feature::Learn);
    }
    Feature::ALL
        .into_iter()
        .filter(|feature| !denied.contains(feature))
        .collect()
}

pub fn allows_offline_search(features: &BTreeSet<Feature>) -> bool {
    OFFLINE_SEARCH.iter().all(|need| features.contains(need))
}
