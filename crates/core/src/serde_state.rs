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

/// Plain integer element of a [`blob`].
pub trait BlobElem: Copy + Default {
    const SIZE: usize;
    fn write_le(self, out: &mut Vec<u8>);
    fn read_le(b: &[u8]) -> Self;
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
blob_elem!(u8, i8, u16, i16, u32, i32, u64, i64);

/// `Vec<T>` of integers as `"z:"` + base64 of the deflate-compressed
/// little-endian bytes. Plain base64 (no prefix) is accepted when loading.
pub mod blob {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::io::{Read, Write};

    pub fn serialize<S: Serializer, T: BlobElem>(v: &[T], s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let mut bytes = Vec::with_capacity(v.len() * T::SIZE);
        for &x in v {
            x.write_le(&mut bytes);
        }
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
        Ok(bytes.chunks(T::SIZE).map(T::read_le).collect())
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
