use crate::backend::VOCAB_SIZE;
use crate::error::OronoError;

/// Validated Orono Tiny CTC vocabulary (`8,708` entries, index `0` = blank `""`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Vocab {
    entries: Vec<String>,
}

impl Vocab {
    /// Parses and validates `vocab.json` bytes against the Orono Tiny contract.
    ///
    /// Contract requirements:
    /// - Valid UTF-8 JSON array of strings
    /// - Exactly `8,708` entries
    /// - Index `0` is the empty string `""` (CTC blank)
    /// - Every index `1..8708` is non-empty
    pub(crate) fn from_json_bytes(bytes: &[u8]) -> Result<Self, OronoError> {
        let entries: Vec<String> = serde_json::from_slice(bytes).map_err(|err| {
            OronoError::InvalidVocab(format!("failed to parse vocab.json: {err}"))
        })?;

        if entries.len() != VOCAB_SIZE {
            return Err(OronoError::InvalidVocab(format!(
                "expected {VOCAB_SIZE} vocabulary entries, got {}",
                entries.len()
            )));
        }

        if !entries[0].is_empty() {
            return Err(OronoError::InvalidVocab(format!(
                "vocab[0] must be empty CTC blank \"\", got {:?}",
                entries[0]
            )));
        }

        if let Some((offset, _)) = entries[1..].iter().enumerate().find(|(_, s)| s.is_empty()) {
            let idx = offset + 1;
            return Err(OronoError::InvalidVocab(format!(
                "vocab[{idx}] must be non-empty"
            )));
        }

        Ok(Self { entries })
    }

    /// Returns total vocabulary size (`8,708`).
    #[allow(dead_code)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns the token string at `index`, if within bounds.
    #[allow(dead_code)]
    pub(crate) fn get(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_entries(len: usize) -> Vec<String> {
        let mut entries = Vec::with_capacity(len);
        if len > 0 {
            entries.push(String::new());
        }
        if len > 1 {
            entries.push("𡸴".to_string()); // U+21E34 (4-byte UTF-8)
        }
        for i in 2..len {
            entries.push(format!("ch{i}"));
        }
        entries
    }

    #[test]
    fn from_json_bytes_accepts_valid_8708_entries_with_supplementary_kanji() {
        let json = serde_json::to_vec(&make_entries(VOCAB_SIZE)).unwrap();
        let vocab = Vocab::from_json_bytes(&json).expect("valid vocab must parse");
        assert_eq!(vocab.len(), VOCAB_SIZE);
        assert_eq!(vocab.get(0), Some(""));
        assert_eq!(vocab.get(1), Some("𡸴"));
        assert_eq!(vocab.get(VOCAB_SIZE), None);
    }

    #[test]
    fn from_json_bytes_rejects_invalid_json_syntax() {
        let err = Vocab::from_json_bytes(b"{not-an-array").unwrap_err();
        assert!(matches!(err, OronoError::InvalidVocab(_)));
    }

    #[test]
    fn from_json_bytes_rejects_wrong_lengths() {
        for bad_len in [0, VOCAB_SIZE - 1, VOCAB_SIZE + 1] {
            let json = serde_json::to_vec(&make_entries(bad_len)).unwrap();
            let err = Vocab::from_json_bytes(&json).unwrap_err();
            assert!(
                matches!(err, OronoError::InvalidVocab(_)),
                "len={bad_len} must fail"
            );
        }
    }

    #[test]
    fn from_json_bytes_rejects_non_empty_blank_at_index_zero() {
        let mut entries = make_entries(VOCAB_SIZE);
        entries[0] = "a".to_string();
        let json = serde_json::to_vec(&entries).unwrap();
        let err = Vocab::from_json_bytes(&json).unwrap_err();
        assert!(matches!(err, OronoError::InvalidVocab(_)));
    }

    #[test]
    fn from_json_bytes_rejects_empty_token_after_index_zero() {
        for bad_idx in [1, VOCAB_SIZE - 1] {
            let mut entries = make_entries(VOCAB_SIZE);
            entries[bad_idx].clear();
            let json = serde_json::to_vec(&entries).unwrap();
            let err = Vocab::from_json_bytes(&json).unwrap_err();
            assert!(
                matches!(err, OronoError::InvalidVocab(_)),
                "empty token at index {bad_idx} must fail"
            );
        }
    }
}
