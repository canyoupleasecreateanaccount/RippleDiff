//! Hash maps for the evaluator and the static phase, which look names up on
//! every step: the standard hasher took a tenth of the time Explore ran. Seeded per process,
//! as the names come from the analyzed code; nothing may depend on their
//! iteration order.

/// `std::collections::HashMap` with a fast hasher.
pub type HashMap<K, V> = std::collections::HashMap<K, V, foldhash::fast::RandomState>;
/// `std::collections::HashSet` with a fast hasher.
pub type HashSet<T> = std::collections::HashSet<T, foldhash::fast::RandomState>;

/// A text many places hold, such as the id of a flow node: a clone shares
/// it. A large repository has millions of them.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(std::sync::Arc<str>);

impl Id {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::ops::Deref for Id {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for Id {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for Id {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Id {
    fn from(text: &str) -> Id {
        Id(text.into())
    }
}

impl From<String> for Id {
    fn from(text: String) -> Id {
        Id(text.into())
    }
}

impl From<&String> for Id {
    fn from(text: &String) -> Id {
        Id(text.as_str().into())
    }
}

impl From<Id> for String {
    fn from(id: Id) -> String {
        (*id.0).to_owned()
    }
}

impl From<&Id> for String {
    fn from(id: &Id) -> String {
        (*id.0).to_owned()
    }
}

impl PartialEq<str> for Id {
    fn eq(&self, other: &str) -> bool {
        *self.0 == *other
    }
}

impl PartialEq<&str> for Id {
    fn eq(&self, other: &&str) -> bool {
        *self.0 == **other
    }
}

impl PartialEq<String> for Id {
    fn eq(&self, other: &String) -> bool {
        *self.0 == **other
    }
}

impl PartialEq<Id> for String {
    fn eq(&self, other: &Id) -> bool {
        **self == *other.0
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::fmt::Debug for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

impl serde::Serialize for Id {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for Id {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Id, D::Error> {
        struct Text;
        impl serde::de::Visitor<'_> for Text {
            type Value = Id;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a string")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Id, E> {
                Ok(SHARED.with_borrow_mut(|known| match known {
                    Some(known) => known.id(text),
                    None => text.into(),
                }))
            }
        }
        deserializer.deserialize_str(Text)
    }
}

thread_local! {
    static SHARED: std::cell::RefCell<Option<Known>> = const { std::cell::RefCell::new(None) };
}

/// What `read` gives, where equal ids it reads (deserializes) share their
/// text.
pub fn sharing<T>(read: impl FnOnce() -> T) -> T {
    SHARED.set(Some(Known::default()));
    let out = read();
    SHARED.set(None);
    out
}

/// Texts met so far, for places that hold the same ones again and again.
#[derive(Default)]
pub struct Known(HashSet<Id>);

impl Known {
    /// The id of `text`: that of an equal one met before.
    pub fn id(&mut self, text: &str) -> Id {
        if let Some(known) = self.0.get(text) {
            return known.clone();
        }
        let id = Id::from(text);
        self.0.insert(id.clone());
        id
    }

    /// Makes `id` share its text with an equal one met before.
    pub fn share(&mut self, id: &mut Id) {
        match self.0.get(id.as_str()) {
            Some(known) => *id = known.clone(),
            None => {
                self.0.insert(id.clone());
            }
        }
    }
}

impl PartialEq<Id> for str {
    fn eq(&self, other: &Id) -> bool {
        *self == *other.0
    }
}

impl PartialEq<Id> for &str {
    fn eq(&self, other: &Id) -> bool {
        **self == *other.0
    }
}
