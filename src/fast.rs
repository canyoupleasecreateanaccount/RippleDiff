//! Hash maps for the evaluator and the static phase, which look names up on
//! every step: the standard hasher took a tenth of the time Explore ran. Seeded per process,
//! as the names come from the analyzed code; nothing may depend on their
//! iteration order.

/// `std::collections::HashMap` with a fast hasher.
pub type HashMap<K, V> = std::collections::HashMap<K, V, foldhash::fast::RandomState>;
/// `std::collections::HashSet` with a fast hasher.
pub type HashSet<T> = std::collections::HashSet<T, foldhash::fast::RandomState>;
