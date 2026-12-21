#![allow(dead_code)]
//! H.264 Annex-B helpers shared by the hardware encoders.
//!
//! VideoToolbox returns AVCC-style length-prefixed NAL units and Media
//! Foundation can return either AVCC or Annex-B with the sequence header in a
//! separate attribute. The media lane always wants Annex-B access units with
//! parameter sets immediately before every IDR.

const START_CODE: [u8; 4] = [0, 0, 0, 1];

/// Iterate NAL payloads (start code stripped) of an Annex-B byte stream.
pub(crate) fn annexb_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut nals = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        let start_len = if data[i..].starts_with(&START_CODE) {
            4
        } else if data[i..].starts_with(&[0, 0, 1]) {
            3
        } else {
            i += 1;
            continue;
        };
        let start = i + start_len;
        let mut end = data.len();
        let mut j = start;
        while j + 3 <= data.len() {
            if data[j..].starts_with(&START_CODE) || data[j..].starts_with(&[0, 0, 1]) {
                end = j;
                break;
            }
            j += 1;
        }
        if end > start {
            nals.push(&data[start..end]);
        }
        i = end;
    }
    nals
}

/// True when the buffer already uses Annex-B start codes.
pub(crate) fn looks_like_annexb(data: &[u8]) -> bool {
    data.starts_with(&START_CODE) || data.starts_with(&[0, 0, 1])
}

/// Convert AVCC length-prefixed NAL units to Annex-B.
pub(crate) fn avcc_to_annexb(data: &[u8], nal_length_size: usize) -> Vec<u8> {
    if !(1..=4).contains(&nal_length_size) {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(data.len() + 32);
    let mut pos = 0usize;
    while pos + nal_length_size <= data.len() {
        let mut len = 0usize;
        for byte in &data[pos..pos + nal_length_size] {
            len = (len << 8) | *byte as usize;
        }
        pos += nal_length_size;
        if len == 0 || pos + len > data.len() {
            break;
        }
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(&data[pos..pos + len]);
        pos += len;
    }
    out
}

/// Normalize a hardware encoder access unit to Annex-B.
pub(crate) fn normalize_to_annexb(data: &[u8], nal_length_size: usize) -> Vec<u8> {
    if looks_like_annexb(data) {
        data.to_vec()
    } else {
        avcc_to_annexb(data, nal_length_size)
    }
}

pub(crate) fn nal_type(nal: &[u8]) -> Option<u8> {
    nal.first().map(|byte| byte & 0x1f)
}

/// True when the Annex-B access unit contains an IDR slice.
pub(crate) fn is_keyframe_annexb(data: &[u8]) -> bool {
    annexb_nals(data)
        .into_iter()
        .any(|nal| nal_type(nal) == Some(5))
}

/// Last seen SPS/PPS (raw NAL payload, no start code).
#[derive(Clone, Default)]
pub(crate) struct ParameterSets {
    pub(crate) sps: Vec<u8>,
    pub(crate) pps: Vec<u8>,
}

impl ParameterSets {
    pub(crate) fn from_nals(sps: &[u8], pps: &[u8]) -> Self {
        Self {
            sps: sps.to_vec(),
            pps: pps.to_vec(),
        }
    }

    pub(crate) fn is_complete(&self) -> bool {
        !self.sps.is_empty() && !self.pps.is_empty()
    }

    /// Record SPS/PPS found in an Annex-B access unit.
    pub(crate) fn ingest_annexb(&mut self, data: &[u8]) {
        for nal in annexb_nals(data) {
            match nal_type(nal) {
                Some(7) if nal.len() > 1 => self.sps = nal.to_vec(),
                Some(8) if nal.len() > 1 => self.pps = nal.to_vec(),
                _ => {}
            }
        }
    }

    /// Ensure an IDR access unit starts with the cached SPS/PPS. Non-keyframes
    /// and frames already carrying parameter sets are returned unchanged.
    pub(crate) fn prepare_access_unit(&self, data: &[u8], keyframe: bool) -> Vec<u8> {
        let already_has_parameter_sets = annexb_nals(data)
            .into_iter()
            .any(|nal| matches!(nal_type(nal), Some(7) | Some(8)));
        if !keyframe || !self.is_complete() || already_has_parameter_sets {
            return data.to_vec();
        }
        let mut out =
            Vec::with_capacity(data.len() + self.sps.len() + self.pps.len() + START_CODE.len() * 2);
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(&self.sps);
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(&self.pps);
        out.extend_from_slice(data);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avcc_is_rewritten_with_four_byte_start_codes() {
        let mut avcc = Vec::new();
        for nal in [&[0x67, 1, 2, 3][..], &[0x68, 9, 8][..], &[0x65, 7, 7][..]] {
            avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
            avcc.extend_from_slice(nal);
        }
        let annexb = normalize_to_annexb(&avcc, 4);
        assert_eq!(
            annexb,
            vec![0, 0, 0, 1, 0x67, 1, 2, 3, 0, 0, 0, 1, 0x68, 9, 8, 0, 0, 0, 1, 0x65, 7, 7]
        );
        assert!(is_keyframe_annexb(&annexb));
    }

    #[test]
    fn annexb_input_is_left_alone() {
        let data = [0, 0, 0, 1, 0x65, 0xaa];
        assert_eq!(normalize_to_annexb(&data, 4), data);
    }

    #[test]
    fn keyframe_gets_cached_parameter_sets_prepended_once() {
        let mut sets = ParameterSets::default();
        let idr_with_sets = [
            0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 1,
        ];
        sets.ingest_annexb(&idr_with_sets);
        assert!(sets.is_complete());
        let idr_only = [0, 0, 0, 1, 0x65, 1, 2];
        let out = sets.prepare_access_unit(&idr_only, true);
        assert_eq!(
            out,
            [0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 1, 2]
        );
        // Already complete access units are not duplicated.
        assert_eq!(
            sets.prepare_access_unit(&idr_with_sets, true),
            idr_with_sets
        );
        // P frames pass through untouched.
        let p = [0, 0, 0, 1, 0x41, 5];
        assert_eq!(sets.prepare_access_unit(&p, false), p);
    }
}
