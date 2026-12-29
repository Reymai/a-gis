//! Keeps every answer under the token budget of the spec (~2,000 tokens).

use serde_json::{Value, json};

/// Largest answer, in bytes of compact JSON: about 2,000 tokens at 4 bytes a token.
pub const MAX_ANSWER_BYTES: usize = 8_000;

fn size(v: &Value) -> usize {
    v.to_string().len()
}

/// The longest array in `v` (by serialised size), as a JSON pointer.
fn largest_array(v: &Value, at: String, best: &mut Option<(usize, String)>) {
    match v {
        Value::Array(a) => {
            if a.len() > 1 {
                let n = size(v);
                if best.as_ref().is_none_or(|(m, _)| n > *m) {
                    *best = Some((n, at.clone()));
                }
            }
            for (i, x) in a.iter().enumerate() {
                largest_array(x, format!("{at}/{i}"), best);
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                let key = k.replace('~', "~0").replace('/', "~1");
                largest_array(x, format!("{at}/{key}"), best);
            }
        }
        _ => {}
    }
}

/// Shortens `v` until it fits in `limit` bytes, the note included: halves the largest array
/// again and again and says what it cut in `truncated`. An answer that still does not fit (one
/// huge value rather than long lists) is replaced by a note that says so.
pub fn fit(mut v: Value, limit: usize) -> Value {
    if size(&v) <= limit {
        return v;
    }
    let mut cuts: Vec<(String, usize, usize)> = vec![];
    for _ in 0..64 {
        let mut best = None;
        largest_array(&v, String::new(), &mut best);
        let Some((_, at)) = best else { break };
        let a = v
            .pointer_mut(&at)
            .and_then(Value::as_array_mut)
            .expect("found above");
        let total = a.len();
        a.truncate(total / 2);
        let kept = a.len();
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
    json!({
        "truncated": "the answer was too large to show even shortened; ask for less, e.g. a \
                      smaller layer or fewer steps per call"
    })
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
