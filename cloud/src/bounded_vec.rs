use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, SeqAccess, Visitor},
};
use std::fmt;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExceededMaxCapacity(pub usize);

impl fmt::Display for ExceededMaxCapacity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "exceeded maximum capacity of {}", self.0)
    }
}

impl std::error::Error for ExceededMaxCapacity {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct BoundedVec<T, const MAX: usize>(Vec<T>);

impl<T, const MAX: usize> BoundedVec<T, MAX> {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn try_from_vec(
        vec: Vec<T>,
    ) -> Result<Self, ExceededMaxCapacity> {
        if vec.len() > MAX {
            return Err(ExceededMaxCapacity(MAX));
        }
        Ok(Self(vec))
    }

    pub fn into_inner(self) -> Vec<T> {
        self.0
    }

    pub fn as_slice(&self) -> &[T] {
        &self.0
    }
}

impl<T, const MAX: usize> Default for BoundedVec<T, MAX> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const MAX: usize> Deref for BoundedVec<T, MAX> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T, const MAX: usize> DerefMut for BoundedVec<T, MAX> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T, const MAX: usize> From<BoundedVec<T, MAX>> for Vec<T> {
    fn from(val: BoundedVec<T, MAX>) -> Self {
        val.0
    }
}

impl<T, const MAX: usize> TryFrom<Vec<T>> for BoundedVec<T, MAX> {
    type Error = ExceededMaxCapacity;

    fn try_from(vec: Vec<T>) -> Result<Self, Self::Error> {
        Self::try_from_vec(vec)
    }
}

impl<'de, T, const MAX: usize> Deserialize<'de> for BoundedVec<T, MAX>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct BoundedVecVisitor<T, const MAX: usize>(PhantomData<T>);

        impl<'de, T, const MAX: usize> Visitor<'de>
            for BoundedVecVisitor<T, MAX>
        where
            T: Deserialize<'de>,
        {
            type Value = BoundedVec<T, MAX>;

            fn expecting(
                &self,
                formatter: &mut fmt::Formatter,
            ) -> fmt::Result {
                write!(formatter, "a sequence of at most {MAX} items")
            }

            fn visit_seq<A>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let initial_cap =
                    seq.size_hint().unwrap_or(0).min(MAX);
                let mut vec = Vec::with_capacity(initial_cap);

                while let Some(item) = seq.next_element::<T>()? {
                    if vec.len() >= MAX {
                        return Err(de::Error::custom(format!(
                            "sequence length exceeded maximum allowed ({MAX})"
                        )));
                    }
                    vec.push(item);
                }

                Ok(BoundedVec(vec))
            }
        }

        deserializer
            .deserialize_seq(BoundedVecVisitor::<T, MAX>(PhantomData))
    }
}

impl<T, const MAX: usize> BoundedVec<T, MAX> {
    pub fn from_array<const N: usize>(array: [T; N]) -> Self {
        const { assert!(N <= MAX, "too many items for BoundedVec") };
        Self(Vec::from(array))
    }
}

#[macro_export]
macro_rules! bounded_vec {
    ($($item:expr),* $(,)?) => {
        $crate::bounded_vec::BoundedVec::from_array([$($item),*])
    };
}
