//! Validate the complete projection before publishing a new revision. Stream
//! rows and placements to avoid allocating a second copy of the grid.
use std::{collections::HashMap, fmt};

use loom_protocol::{MAX_OBJECT, Result, snapshot_required};
use serde::{
    Deserialize, Deserializer,
    de::{Error, SeqAccess, Visitor},
};

pub type Images = HashMap<u64, usize>;

#[derive(Deserialize)]
struct Snapshot {
    revision: u64,
    rows: Rows,
    lines: usize,
    columns: usize,
    text_truncated: bool,
    #[serde(deserialize_with = "images")]
    images: Images,
}

struct Rows(usize);

impl<'de> Deserialize<'de> for Rows {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Count;
        impl<'de> Visitor<'de> for Count {
            type Value = Rows;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("bounded rows of text")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Rows, A::Error> {
                let mut count = 0;
                let mut remaining = 256usize * 1024;
                while let Some(row) = seq.next_element::<String>()? {
                    count += 1;
                    remaining = remaining
                        .checked_sub(row.len())
                        .ok_or_else(|| A::Error::custom("text limit"))?;
                }
                Ok(Rows(count))
            }
        }
        d.deserialize_seq(Count)
    }
}

#[derive(Deserialize)]
struct Placement {
    version: u64,
    width: usize,
    height: usize,
    byte_len: usize,
}

fn images<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Images, D::Error> {
    struct Index;
    impl<'de> Visitor<'de> for Index {
        type Value = Images;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("bounded RGBA placements")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Images, A::Error> {
            let mut index = Images::new();
            let mut remaining = MAX_OBJECT;
            let mut count = 0;
            while let Some(p) = seq.next_element::<Placement>()? {
                count += 1;
                if count > 128
                    || p.byte_len == 0
                    || p.width.checked_mul(p.height).and_then(|n| n.checked_mul(4))
                        != Some(p.byte_len)
                {
                    return Err(A::Error::custom("invalid placement"));
                }
                if let Some(old) = index.insert(p.version, p.byte_len) {
                    if old != p.byte_len {
                        return Err(A::Error::custom("inconsistent image"));
                    }
                } else {
                    remaining = remaining
                        .checked_sub(p.byte_len)
                        .ok_or_else(|| A::Error::custom("pixel budget"))?;
                }
            }
            Ok(index)
        }
    }
    d.deserialize_seq(Index)
}

pub fn validate(bytes: &[u8], revision: u64) -> Result<Images> {
    // Includes JSON escaping, empty rows and all placement metadata.
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(snapshot_required());
    }
    let s: Snapshot = serde_json::from_slice(bytes).map_err(|_| snapshot_required())?;
    if s.revision != revision
        || s.lines == 0
        || s.columns == 0
        || s.columns.saturating_mul(s.lines) > 256 * 1024
        || s.rows.0 > s.lines
        || (!s.text_truncated && s.rows.0 != s.lines)
    {
        return Err(snapshot_required());
    }
    Ok(s.images)
}

#[test]
fn snapshot_validation_rejects_wrong_shape_and_deduplicates_pixels() {
    use serde_json::json;
    let placement = json!({"version":1,"width":4096,"height":4096,"byte_len":MAX_OBJECT});
    let mut frame = json!({"revision":1,"lines":1,"columns":1,"text_truncated":false,"rows":["x"],
        "images":[placement,placement]});
    let check = |v: &serde_json::Value| validate(&serde_json::to_vec(v).unwrap(), 1);
    assert_eq!(check(&frame).unwrap().len(), 1);
    frame["images"][1]["version"] = json!(2);
    assert!(check(&frame).is_err());
    frame["images"] = json!([{"version":1,"width":1,"height":1,"byte_len":8}]);
    assert!(check(&frame).is_err());
    frame["images"] = json!([]);
    frame["rows"] = json!([null]);
    assert!(check(&frame).is_err());
}
