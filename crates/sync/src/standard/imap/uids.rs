//! Sets of message UIDs. Mailboxes are mostly contiguous, so a set is kept as ranges
//! and its text form stays small enough for a cursor.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use std::fmt;

/// Ascending ranges that neither overlap nor touch. Zero is not a UID.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Uids(Vec<(u32, u32)>);

impl Uids {
    fn ordered(mut ranges: Vec<(u32, u32)>) -> Self {
        ranges.retain(|r| r.0 > 0);
        ranges.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::new();
        for (first, last) in ranges {
            match out.last_mut() {
                Some(r) if first <= r.1.saturating_add(1) => r.1 = r.1.max(last),
                _ => out.push((first, last)),
            }
        }
        Self(out)
    }

    /// Reads a set such as `7,9:12`. The bounds of a range can come in any order.
    pub fn parse(text: &str) -> Option<Self> {
        let number = |s: &str| {
            let digits = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| s.parse().ok()).flatten().filter(|&n| n > 0)
        };
        let range = |s: &str| {
            let (a, b) = s.split_once(':').unwrap_or((s, s));
            let (a, b): (u32, u32) = (number(a)?, number(b)?);
            Some((a.min(b), a.max(b)))
        };
        let ranges: Option<Vec<_>> = text.split(',').map(range).collect();
        ranges.map(Self::ordered)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> u64 {
        self.0.iter().map(|r| u64::from(r.1 - r.0) + 1).sum()
    }

    pub fn min(&self) -> Option<u32> {
        self.0.first().map(|r| r.0)
    }

    pub fn max(&self) -> Option<u32> {
        self.0.last().map(|r| r.1)
    }

    pub fn contains(&self, uid: u32) -> bool {
        let at = self.0.partition_point(|r| r.1 < uid);
        self.0.get(at).is_some_and(|r| r.0 <= uid)
    }

    pub fn insert(&mut self, uid: u32) {
        if !self.contains(uid) {
            *self = self.or(&Self::from_iter([uid]));
        }
    }

    pub fn remove(&mut self, uid: u32) {
        if self.contains(uid) {
            *self = self.minus(&Self::from_iter([uid]));
        }
    }

    pub fn or(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a || b)
    }

    pub fn and(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a && b)
    }

    pub fn minus(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a && !b)
    }

    /// Members of exactly one of the sets.
    pub fn differ(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a != b)
    }

    pub fn above(&self, uid: u32) -> Self {
        let low = (uid > 0).then_some((1, uid));
        self.minus(&Self(low.into_iter().collect()))
    }

    /// Removes and returns up to `count` members, the highest first.
    pub fn take(&mut self, count: usize) -> Vec<u32> {
        let taken: Vec<u32> = self.newest().take(count).collect();
        if let Some(&lowest) = taken.last() {
            *self = self.minus(&Self(vec![(lowest, u32::MAX)]));
        }
        taken
    }

    pub fn newest(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().rev().flat_map(|r| (r.0..=r.1).rev())
    }

    /// Walks over both sets and keeps the stretches that `keep` accepts.
    fn combine(&self, other: &Self, keep: fn(bool, bool) -> bool) -> Self {
        let mut out: Vec<(u32, u32)> = Vec::new();
        let mut a = self.0.iter().copied().peekable();
        let mut b = other.0.iter().copied().peekable();
        let mut at = 1u64;
        loop {
            while a.next_if(|r| u64::from(r.1) < at).is_some() {}
            while b.next_if(|r| u64::from(r.1) < at).is_some() {}
            // Whether the set covers this position, and up to where that holds.
            let state = |range: Option<&(u32, u32)>| match range {
                None => (false, u64::MAX),
                Some(r) if u64::from(r.0) > at => (false, u64::from(r.0)),
                Some(r) => (true, u64::from(r.1) + 1),
            };
            let ((in_a, end_a), (in_b, end_b)) = (state(a.peek()), state(b.peek()));
            let end = end_a.min(end_b);
            if end == u64::MAX {
                return Self(out);
            }
            if keep(in_a, in_b) {
                let (first, last) = (at as u32, (end - 1) as u32);
                match out.last_mut() {
                    Some(r) if r.1 + 1 == first => r.1 = last,
                    _ => out.push((first, last)),
                }
            }
            at = end;
        }
    }

    fn encode(&self) -> String {
        let mut bytes = Vec::new();
        let mut number = |mut n: u32| {
            while n >= 0x80 {
                bytes.push(n as u8 | 0x80);
                n >>= 7;
            }
            bytes.push(n as u8);
        };
        let mut end = 0;
        for &(first, last) in &self.0 {
            number(first - end);
            number(last - first);
            end = last;
        }
        URL_SAFE_NO_PAD.encode(bytes)
    }

    fn decode(text: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
        let mut numbers = Vec::new();
        let (mut value, mut shift) = (0u64, 0);
        for byte in bytes {
            value |= u64::from(byte & 0x7f) << shift;
            shift += 7;
            if byte < 0x80 {
                numbers.push(value);
                (value, shift) = (0, 0);
            } else if shift > 28 {
                return None;
            }
        }
        if shift > 0 || numbers.len() % 2 > 0 {
            return None;
        }
        let mut out = Vec::new();
        let mut end = 0u64;
        for pair in numbers.as_chunks::<2>().0 {
            let first = end + pair[0];
            // Ranges that touch or overlap were not written by `encode`.
            if first <= end + u64::from(!out.is_empty()) {
                return None;
            }
            end = first + pair[1];
            out.push((u32::try_from(first).ok()?, u32::try_from(end).ok()?));
        }
        Some(Self(out))
    }
}

impl FromIterator<u32> for Uids {
    fn from_iter<I: IntoIterator<Item = u32>>(uids: I) -> Self {
        Self::ordered(uids.into_iter().map(|n| (n, n)).collect())
    }
}

impl Extend<u32> for Uids {
    fn extend<I: IntoIterator<Item = u32>>(&mut self, uids: I) {
        *self = self.or(&uids.into_iter().collect());
    }
}

/// The form that commands use.
impl fmt::Display for Uids {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (n, (first, last)) in self.0.iter().enumerate() {
            let comma = if n > 0 { "," } else { "" };
            if first == last {
                write!(f, "{comma}{first}")?;
            } else {
                write!(f, "{comma}{first}:{last}")?;
            }
        }
        Ok(())
    }
}

impl Serialize for Uids {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.encode())
    }
}

impl<'de> Deserialize<'de> for Uids {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Self::decode(&text).ok_or_else(|| D::Error::custom("invalid UID set"))
    }
}
