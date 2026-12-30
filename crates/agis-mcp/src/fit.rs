//! Keeps every answer under the token budget of the spec (~2,000 tokens).

use serde_json::{Value, json};

/// Largest answer, in bytes of compact JSON: about 2,000 tokens at 4 bytes a token.
pub const MAX_ANSWER_BYTES: usize = 8_000;

fn size(v: &Value) -> usize {
    v.to_string().len()
}

/// The longest list in `v` (by serialised size), as a JSON pointer: an array, or the fields of
/// the only row left under `rows`.
fn largest_list(v: &Value, at: String, best: &mut Option<(usize, String)>) {
    if let Value::Object(o) = v
        && o.len() > 1
        && !o.get("properties").is_some_and(Value::is_object)
        && (at.ends_with("/rows/0") || at.ends_with("/rows/0/properties"))
    {
        let n = size(v);
        if best.as_ref().is_none_or(|(m, _)| n > *m) {
            *best = Some((n, at));
        }
        return;
    }
    match v {
        Value::Array(a) => {
            if a.len() > 1 {
                let n = size(v);
                if best.as_ref().is_none_or(|(m, _)| n > *m) {
                    *best = Some((n, at.clone()));
                }
                // Whole rows go before fields of a row.
                if at.ends_with("/rows") {
                    return;
                }
            }
            for (i, x) in a.iter().enumerate() {
                largest_list(x, format!("{at}/{i}"), best);
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                let key = k.replace('~', "~0").replace('/', "~1");
                largest_list(x, format!("{at}/{key}"), best);
            }
        }
        _ => {}
    }
}

/// Shortens `v` until it fits in `limit` bytes, the note included: halves the largest list
/// again and again and says what it cut in `truncated`. An answer that still does not fit (one
/// huge value rather than long lists) is replaced by a note that says so.
pub fn fit(mut v: Value, limit: usize) -> Value {
    if size(&v) <= limit {
        return v;
    }
    let mut cuts: Vec<(String, usize, usize)> = vec![];
    for _ in 0..64 {
        let mut best = None;
        largest_list(&v, String::new(), &mut best);
        let Some((_, at)) = best else { break };
        let (total, kept) = match v.pointer_mut(&at).expect("found above") {
            Value::Array(a) => {
                let total = a.len();
                a.truncate(total / 2);
                (total, a.len())
            }
            Value::Object(o) => {
                let total = o.len();
                let mut left = total / 2;
                o.retain(|_, _| {
                    let keep = left > 0;
                    left = left.saturating_sub(1);
                    keep
                });
                (total, o.len())
            }
            _ => unreachable!("a list"),
        };
        match cuts.iter_mut().find(|(p, _, _)| *p == at) {
            Some(c) => c.2 = kept,
            None => cuts.push((at, total, kept)),
        }
        // Measure with the note, which is part of the answer.
        if let Some(o) = v.as_object_mut() {
            o.insert("truncated".into(), note(&cuts));
        }
        if size(&v) <= limit {
            return v;
        }
    }
    let mut short = json!({
        "truncated": "the call worked, but its answer was too large to show even shortened; ask \
                      for less, e.g. a smaller layer or fewer steps per call"
    });
    // After `run`, the layers that were added.
    if let Some(s) = v.get("session").filter(|s| size(s) < limit / 2) {
        short["session"] = s.clone();
    }
    short
}

fn note(cuts: &[(String, usize, usize)]) -> Value {
    let cuts: Vec<Value> = cuts
        .iter()
        .map(|(p, total, kept)| {
            json!(format!(
                "{} shows {kept} of {total} items",
                if p.is_empty() { "/" } else { p }
            ))
        })
        .collect();
    json!({"why": "answers are kept under ~2,000 tokens", "cuts": cuts})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_answers_are_untouched() {
        let v = json!({"a": [1, 2, 3]});
        assert_eq!(fit(v.clone(), 100), v);
    }

    #[test]
    fn large_arrays_are_halved_with_a_note() {
        let v = json!({"layers": (0..1000).map(|i| json!({"id": i})).collect::<Vec<_>>(), "x": 1});
        let f = fit(v, 2000);
        assert!(f.to_string().len() <= 2000);
        assert_eq!(f["x"], 1);
        let cut = f["truncated"]["cuts"][0].as_str().unwrap();
        assert!(cut.starts_with("/layers shows"), "{cut}");
    }

    /// Review of #59: one wide row must not cost the whole answer.
    #[test]
    fn a_wide_row_loses_fields_not_the_answer() {
        let row: Value = (0..40)
            .map(|i| (format!("поле_{i:02}"), json!("ā".repeat(150))))
            .collect::<serde_json::Map<_, _>>()
            .into();
        for row in [
            row.clone(),
            json!({"properties": row, "geometry": {"type": "Point"}}),
        ] {
            let v =
                json!({"layers": [{"id": "r", "step": 1, "rows": [row, row]}], "session": ["r"]});
            let f = fit(v, 8_000);
            assert!(f.to_string().len() <= 8_000);
            let layer = &f["layers"][0];
            assert_eq!((&layer["id"], &layer["step"]), (&json!("r"), &json!(1)));
            let kept = layer["rows"][0]
                .get("properties")
                .unwrap_or(&layer["rows"][0]);
            assert_eq!(kept.as_object().unwrap().len(), 20, "{f}");
            let cuts = f["truncated"]["cuts"].to_string();
            assert!(cuts.contains("rows shows 1 of 2"), "{cuts}");
            assert!(cuts.contains("shows 20 of 40"), "{cuts}");
        }
        let f = fit(json!({"x": "y".repeat(9_000), "session": ["r"]}), 8_000);
        assert_eq!(f["session"], json!(["r"]));
    }

    /// Review of #27: an answer that halving brings just under the limit must keep its content
    /// once the note is added, not be replaced by the fallback.
    #[test]
    fn the_note_counts_towards_the_limit() {
        let items: Vec<Value> = (0..60).map(|i| json!(format!("item {i:04}"))).collect();
        let v = json!({"layers": items, "rest": "x".repeat(7_500)});
        let f = fit(v, 8_000);
        assert!(f.to_string().len() <= 8_000);
        assert_eq!(f["rest"].as_str().map(str::len), Some(7_500), "{f}");
        assert!(f["truncated"]["cuts"].is_array());
    }
}
