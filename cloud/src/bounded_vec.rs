use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, SeqAccess, Visitor},
};
use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapacityError {
    pub actual: usize,
    pub min: usize,
    pub max: usize,
}

pub type ExceededMaxCapacity = CapacityError;

impl fmt::Display for CapacityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "collection length {} is outside {}..={}",
            self.actual, self.min, self.max
        )
    }
}

impl std::error::Error for CapacityError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct BoundedVec<T, const UPPER: usize, const LOWER: usize = 0>(
    Vec<T>,
);

impl<T, const UPPER: usize, const LOWER: usize>
    BoundedVec<T, UPPER, LOWER>
{
    pub fn try_from_vec(vec: Vec<T>) -> Result<Self, CapacityError> {
        const {
            assert!(LOWER <= UPPER, "lower bound exceeds upper bound")
        };
        if !(LOWER..=UPPER).contains(&vec.len()) {
            return Err(CapacityError {
                actual: vec.len(),
                min: LOWER,
                max: UPPER,
            });
        }
        Ok(Self(vec))
    }

    pub fn into_inner(self) -> Vec<T> {
        self.0
    }

    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        self.0.get_mut(index)
    }

    pub fn from_array<const N: usize>(array: [T; N]) -> Self {
        const {
            assert!(LOWER <= UPPER, "lower bound exceeds upper bound")
        };
        const { assert!(N >= LOWER, "too few items for BoundedVec") };
        const { assert!(N <= UPPER, "too many items for BoundedVec") };
        Self(Vec::from(array))
    }
}

impl<T, const UPPER: usize> BoundedVec<T, UPPER, 0> {
    pub fn new() -> Self {
        Self(Vec::new())
    }
}

impl<T, const UPPER: usize> Default for BoundedVec<T, UPPER, 0> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const UPPER: usize, const LOWER: usize> Deref
    for BoundedVec<T, UPPER, LOWER>
{
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T, const UPPER: usize, const LOWER: usize>
    From<BoundedVec<T, UPPER, LOWER>> for Vec<T>
{
    fn from(val: BoundedVec<T, UPPER, LOWER>) -> Self {
        val.0
    }
}

impl<T, const UPPER: usize, const LOWER: usize> TryFrom<Vec<T>>
    for BoundedVec<T, UPPER, LOWER>
{
    type Error = CapacityError;

    fn try_from(vec: Vec<T>) -> Result<Self, Self::Error> {
        Self::try_from_vec(vec)
    }
}

impl<'de, T, const UPPER: usize, const LOWER: usize> Deserialize<'de>
    for BoundedVec<T, UPPER, LOWER>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct BoundedVecVisitor<T, const UPPER: usize, const LOWER: usize>(
            PhantomData<T>,
        );

        impl<'de, T, const UPPER: usize, const LOWER: usize>
            Visitor<'de> for BoundedVecVisitor<T, UPPER, LOWER>
        where
            T: Deserialize<'de>,
        {
            type Value = BoundedVec<T, UPPER, LOWER>;

            fn expecting(
                &self,
                formatter: &mut fmt::Formatter,
            ) -> fmt::Result {
                write!(
                    formatter,
                    "a sequence containing {LOWER}..={UPPER} items"
                )
            }

            fn visit_seq<A>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let initial_cap =
                    seq.size_hint().unwrap_or(0).min(UPPER);
                let mut vec = Vec::with_capacity(initial_cap);

                while let Some(item) = seq.next_element::<T>()? {
                    if vec.len() >= UPPER {
                        return Err(de::Error::custom(format!(
                            "sequence length exceeded maximum allowed ({UPPER})"
                        )));
                    }
                    vec.push(item);
                }
                if vec.len() < LOWER {
                    return Err(de::Error::custom(format!(
                        "sequence contains {} items; minimum allowed is {LOWER}",
                        vec.len()
                    )));
                }

                Ok(BoundedVec(vec))
            }
        }

        deserializer.deserialize_seq(BoundedVecVisitor::<
            T,
            UPPER,
            LOWER,
        >(PhantomData))
    }
}

#[macro_export]
macro_rules! bounded_vec {
    ($($item:expr),* $(,)?) => {
        $crate::bounded_vec::BoundedVec::from_array([$($item),*])
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_values_inside_inclusive_bounds() {
        let values =
            BoundedVec::<_, 3, 1>::try_from_vec(vec![1, 2]).unwrap();
        assert_eq!(values.as_slice(), &[1, 2]);
    }

    #[test]
    fn rejects_lower_and_upper_violations() {
        assert_eq!(
            BoundedVec::<u8, 3, 1>::try_from_vec(Vec::new())
                .unwrap_err()
                .actual,
            0
        );
        assert_eq!(
            BoundedVec::<_, 3, 1>::try_from_vec(vec![1, 2, 3, 4])
                .unwrap_err()
                .actual,
            4
        );
    }

    #[test]
    fn deserialization_enforces_both_bounds() {
        let encoded =
            postcard::to_allocvec(&Vec::<u8>::new()).unwrap();
        assert!(
            postcard::from_bytes::<BoundedVec<u8, 3, 1>>(&encoded)
                .is_err()
        );
        let encoded =
            postcard::to_allocvec(&vec![1_u8, 2, 3, 4]).unwrap();
        assert!(
            postcard::from_bytes::<BoundedVec<u8, 3, 1>>(&encoded)
                .is_err()
        );
    }

    #[test]
    fn zero_lower_bound_preserves_empty_collections() {
        assert!(BoundedVec::<u8, 3>::new().is_empty());
    }
}
