//! Serde helpers for emulator save states.
//!
//! Components derive `Serialize`/`Deserialize` and use these adapters for
//! fields serde cannot handle directly or would encode inefficiently:
//!
//! - [`big_array`]: fixed arrays longer than 32 elements (`[T; N]`).
//! - [`big_array2`]: two-dimensional fixed arrays (`[[T; M]; N]`).
//! - [`big_array_cell`]: such an array in a `RefCell`.
//! - [`blob_inline`]: large arrays held directly (`[u8; N]`), as [`blob`].
//! - [`blob_array`]: large boxed arrays (`Box<[u16; N]>`), as [`blob`].
//! - [`blob`]: large memories (`Vec<u8>`, `Vec<u16>`, ...) stored as one
//!   string (`"z:"` + base64 of the deflate-compressed little-endian bytes)
//!   instead of a JSON number array.
//!
//! ```
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize)]
//! struct Chip {
//!     #[serde(with = "emu_core::serde_state::big_array")]
//!     table: [u8; 64],
//!     #[serde(with = "emu_core::serde_state::blob")]
//!     ram: Vec<u16>,
//! }
//! ```

use serde::de::{DeserializeOwned, Error};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// `[T; N]` for any `N`, encoded as a sequence.
pub mod big_array {
    use super::*;

    pub fn serialize<S: Serializer, T: Serialize, const N: usize>(
        a: &[T; N],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(a.iter())
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: DeserializeOwned, const N: usize>(
        d: D,
    ) -> Result<[T; N], D::Error> {
        let v: Vec<T> = Vec::deserialize(d)?;
        let len = v.len();
        v.try_into()
            .map_err(|_| D::Error::invalid_length(len, &"fixed-size array"))
    }
}

/// `RefCell<[T; N]>` for any `N`, encoded like [`big_array`].
pub mod big_array_cell {
    use super::*;
    use std::cell::RefCell;

    pub fn serialize<S: Serializer, T: Serialize, const N: usize>(
        a: &RefCell<[T; N]>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        big_array::serialize(&a.borrow(), s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: DeserializeOwned, const N: usize>(
        d: D,
    ) -> Result<RefCell<[T; N]>, D::Error> {
        big_array::deserialize(d).map(RefCell::new)
    }
}

/// `[[T; M]; N]` for any sizes, encoded as one flat sequence.
pub mod big_array2 {
    use super::*;

    pub fn serialize<S: Serializer, T: Serialize, const M: usize, const N: usize>(
        a: &[[T; M]; N],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(a.iter().flatten())
    }

    pub fn deserialize<
        'de,
        D: Deserializer<'de>,
        T: DeserializeOwned + Copy + Default,
        const M: usize,
        const N: usize,
    >(
        d: D,
    ) -> Result<[[T; M]; N], D::Error> {
        let v: Vec<T> = Vec::deserialize(d)?;
        if v.len() != M * N {
            return Err(D::Error::invalid_length(v.len(), &"flattened 2D array"));
        }
        let mut out = [[T::default(); M]; N];
        for (i, x) in v.into_iter().enumerate() {
            out[i / M][i % M] = x;
        }
        Ok(out)
    }
}

/// `[f32; N]` by bit pattern. A value that a guest sets can be anything, and
/// JSON has no NaN or infinity.
pub mod f32_bits {
    use super::*;

    pub fn serialize<S: Serializer, const N: usize>(a: &[f32; N], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(a.iter().map(|v| v.to_bits()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        d: D,
    ) -> Result<[f32; N], D::Error> {
        let bits: [u32; N] = big_array::deserialize(d)?;
        Ok(bits.map(f32::from_bits))
    }
}

/// One `f32` by bit pattern, like [`f32_bits`].
pub mod f32_bit {
    use super::*;

    pub fn serialize<S: Serializer>(v: &f32, s: S) -> Result<S::Ok, S::Error> {
        v.to_bits().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
        u32::deserialize(d).map(f32::from_bits)
    }
}

/// `Vec<f32>` by bit pattern as a [`blob`]: exact, and much shorter than as
/// numbers.
pub mod f32_blob {
    use super::*;

    pub fn serialize<S: Serializer>(v: &[f32], s: S) -> Result<S::Ok, S::Error> {
        let bits: Vec<u32> = v.iter().map(|v| v.to_bits()).collect();
        blob::serialize(&bits, s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<f32>, D::Error> {
        let bits: Vec<u32> = blob::deserialize(d)?;
        Ok(bits.into_iter().map(f32::from_bits).collect())
    }
}

/// `[f64; N]` by bit pattern, like [`f32_bits`].
pub mod f64_bits {
    use super::*;

    pub fn serialize<S: Serializer, const N: usize>(a: &[f64; N], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(a.iter().map(|v| v.to_bits()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        d: D,
    ) -> Result<[f64; N], D::Error> {
        let bits: [u64; N] = big_array::deserialize(d)?;
        Ok(bits.map(f64::from_bits))
    }
}

/// One `f64` by bit pattern, like [`f32_bits`].
pub mod f64_bit {
    use super::*;

    pub fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
        v.to_bits().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        u64::deserialize(d).map(f64::from_bits)
    }
}

/// `[[f32; M]; N]`, encoded like [`f32_bits`] as one flat sequence.
pub mod f32_bits2 {
    use super::*;

    pub fn serialize<S: Serializer, const M: usize, const N: usize>(
        a: &[[f32; M]; N],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(a.iter().flatten().map(|v| v.to_bits()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, const M: usize, const N: usize>(
        d: D,
    ) -> Result<[[f32; M]; N], D::Error> {
        let bits: [[u32; M]; N] = big_array2::deserialize(d)?;
        Ok(bits.map(|row| row.map(f32::from_bits)))
    }
}

/// Plain integer element of a [`blob`].
pub trait BlobElem: Copy + Default {
    const SIZE: usize;
    fn write_le(self, out: &mut Vec<u8>);
    fn read_le(b: &[u8]) -> Self;

    /// The little-endian bytes of all of `v`
    fn bytes_of(v: &[Self]) -> std::borrow::Cow<'_, [u8]> {
        let mut bytes = Vec::with_capacity(v.len() * Self::SIZE);
        for &x in v {
            x.write_le(&mut bytes);
        }
        bytes.into()
    }

    /// The values that [`Self::bytes_of`] made `bytes` from: a multiple of
    /// [`Self::SIZE`]
    fn from_bytes(bytes: Vec<u8>) -> Vec<Self> {
        bytes.chunks(Self::SIZE).map(Self::read_le).collect()
    }
}

/// Bytes are a blob as they are, which matters for a memory of many megabytes.
impl BlobElem for u8 {
    const SIZE: usize = 1;
    fn write_le(self, out: &mut Vec<u8>) {
        out.push(self);
    }
    fn read_le(b: &[u8]) -> Self {
        b[0]
    }
    fn bytes_of(v: &[Self]) -> std::borrow::Cow<'_, [u8]> {
        v.into()
    }
    fn from_bytes(bytes: Vec<u8>) -> Vec<Self> {
        bytes
    }
}

macro_rules! blob_elem {
    ($($t:ty),*) => {$(
        impl BlobElem for $t {
            const SIZE: usize = std::mem::size_of::<$t>();
            fn write_le(self, out: &mut Vec<u8>) {
                out.extend_from_slice(&self.to_le_bytes());
            }
            fn read_le(b: &[u8]) -> Self {
                let mut a = [0u8; std::mem::size_of::<$t>()];
                a.copy_from_slice(b);
                <$t>::from_le_bytes(a)
            }
        }
    )*};
}
blob_elem!(i8, u16, i16, u32, i32, u64, i64, f32);

/// `Vec<T>` of numbers as `"z:"` + base64 of the deflate-compressed
/// little-endian bytes. Plain base64 (no prefix) is accepted when loading.
pub mod blob {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::io::{Read, Write};

    pub fn serialize<S: Serializer, T: BlobElem>(v: &[T], s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let bytes = T::bytes_of(v);
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(&bytes).map_err(S::Error::custom)?;
        let packed = z.finish().map_err(S::Error::custom)?;
        s.serialize_str(&format!("z:{}", STANDARD.encode(packed)))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: BlobElem>(d: D) -> Result<Vec<T>, D::Error> {
        let text = String::deserialize(d)?;
        let bytes = match text.strip_prefix("z:") {
            Some(b64) => {
                let packed = STANDARD.decode(b64.as_bytes()).map_err(D::Error::custom)?;
                let mut out = Vec::new();
                flate2::read::DeflateDecoder::new(packed.as_slice())
                    .read_to_end(&mut out)
                    .map_err(D::Error::custom)?;
                out
            }
            None => STANDARD.decode(text.as_bytes()).map_err(D::Error::custom)?,
        };
        if bytes.len() % T::SIZE != 0 {
            return Err(D::Error::custom(
                "blob length is not a multiple of the element size",
            ));
        }
        Ok(T::from_bytes(bytes))
    }
}

/// `Box<[T; N]>` of integers, encoded like [`blob`].
pub mod blob_array {
    use super::*;

    pub fn serialize<S: Serializer, T: BlobElem, const N: usize>(
        a: &[T; N],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        blob::serialize(a, s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: BlobElem, const N: usize>(
        d: D,
    ) -> Result<Box<[T; N]>, D::Error> {
        let v: Vec<T> = blob::deserialize(d)?;
        let len = v.len();
        v.into_boxed_slice()
            .try_into()
            .map_err(|_| D::Error::invalid_length(len, &"fixed-size array"))
    }
}

/// `[T; N]` of integers, encoded like [`blob`].
pub mod blob_inline {
    use super::*;

    pub fn serialize<S: Serializer, T: BlobElem, const N: usize>(
        a: &[T; N],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        blob::serialize(a, s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: BlobElem, const N: usize>(
        d: D,
    ) -> Result<[T; N], D::Error> {
        let v: Vec<T> = blob::deserialize(d)?;
        let len = v.len();
        v.try_into()
            .map_err(|_| D::Error::invalid_length(len, &"fixed-size array"))
    }
}

/// `Option<Vec<T>>` of integers, encoded like [`blob`], or null.
pub mod blob_option {
    use super::*;

    pub fn serialize<S: Serializer, T: BlobElem>(
        v: &Option<Vec<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match v {
            Some(v) => blob::serialize(v, s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: BlobElem>(
        d: D,
    ) -> Result<Option<Vec<T>>, D::Error> {
        Ok(Option::<Blob<T>>::deserialize(d)?.map(|blob| blob.0))
    }
}

/// An integer memory on its own, for state structs that borrow or optionally
/// hold one. Encoded like [`blob`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent, bound = "")]
pub struct Blob<T: BlobElem>(#[serde(with = "blob")] pub Vec<T>);

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct S {
        #[serde(with = "big_array")]
        a: [u16; 40],
        #[serde(with = "big_array2")]
        b: [[i16; 33]; 2],
        #[serde(with = "blob")]
        c: Vec<u16>,
        #[serde(with = "big_array_cell")]
        d: std::cell::RefCell<[u8; 40]>,
        #[serde(with = "blob_inline")]
        e: [u8; 40],
        f: Option<Blob<u8>>,
    }

    #[test]
    fn round_trip() {
        let mut s = S {
            a: [0; 40],
            b: [[0; 33]; 2],
            c: vec![0x1234, 0xFFFF, 0],
            d: [3; 40].into(),
            e: [4; 40],
            f: Some(Blob(vec![1, 2])),
        };
        s.a[39] = 7;
        s.b[1][32] = -5;
        let v = serde_json::to_value(&s).unwrap();
        assert!(v["c"].is_string());
        let back: S = serde_json::from_value(v).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn wrong_length_is_an_error() {
        let mut v = serde_json::to_value(Blob(vec![0u8; 39])).unwrap();
        assert!(blob_inline::deserialize::<_, u8, 40>(&v).is_err());
        v = "z:not base64".into();
        assert!(Blob::<u8>::deserialize(&v).is_err());
    }

    /// Save states go through text, which must not change filter values.
    #[test]
    fn floats_survive_text() {
        for i in 1..2000 {
            let x = (i as f64).sqrt() * 1e-3 / 7.0;
            let text = serde_json::to_string(&x).unwrap();
            assert_eq!(serde_json::from_str::<f64>(&text).unwrap(), x);
        }
    }
}
