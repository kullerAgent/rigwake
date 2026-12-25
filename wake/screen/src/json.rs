//! JSON the helper writes and reads: an object with its fields in a fixed order, and
//! an object that must have exactly the fields named.

use serde_json::{Map, Value};

/// One JSON object, with its fields in the order given. Every name and value is
/// written by serde_json, so quotes, backslashes and control characters are escaped.
pub fn object(fields: &[(&str, Value)]) -> String {
    let mut text = String::from("{");
    for (at, (name, value)) in fields.iter().enumerate() {
        if at > 0 {
            text.push(',');
        }
        text.push_str(&Value::from(*name).to_string());
        text.push(':');
        text.push_str(&value.to_string());
    }
    text.push('}');
    text
}

/// The object in `text`, if its field names are exactly `names`, in any order. Text
/// that isn't JSON, or isn't an object, gives None too. A name given twice keeps its
/// last value, as `JSON.parse` does.
pub fn exact(text: &str, names: &[&str]) -> Option<Map<String, Value>> {
    let Value::Object(fields) = serde_json::from_str::<Value>(text).ok()? else {
        return None;
    };
    if fields.len() != names.len() || !names.iter().all(|name| fields.contains_key(*name)) {
        return None;
    }
    Some(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn object_keeps_field_order_and_escapes() {
        assert_eq!(object(&[]), "{}");
        let text = object(&[
            ("y", "hello".into()),
            ("v", 1.into()),
            ("a", true.into()),
            ("n", Value::Null),
            ("x", 1.5.into()),
            ("list", vec![1, 2].into()),
        ]);
        assert_eq!(text, r#"{"y":"hello","v":1,"a":true,"n":null,"x":1.5,"list":[1,2]}"#);
        let text = object(&[("say \"hi\"", "a\\b\n\u{1}\u{e9}".into())]);
        assert_eq!(text, r#"{"say \"hi\"":"a\\b\n\u0001é"}"#);
        // What comes out is JSON that reads back as the same fields.
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back["say \"hi\""], "a\\b\n\u{1}\u{e9}");
    }

    #[test]
    fn exact_wants_exactly_the_named_fields() {
        let text = r#"{"y":"start","sid":"0123456789abcdef","t":1796774400}"#;
        let fields = exact(text, &["y", "sid", "t"]).expect("the three fields");
        assert_eq!(fields["y"], "start");
        assert_eq!(fields["t"].as_u64(), Some(1_796_774_400));
        // The names may be listed in any order.
        assert!(exact(text, &["t", "y", "sid"]).is_some());
        assert_eq!(exact("{}", &[]).map(|fields| fields.len()), Some(0));
        for (bad, names) in [
            (text, &["y", "sid"][..]),
            (text, &["y", "sid", "t", "sdp"][..]),
            (text, &["y", "sid", "time"][..]),
            (r#"{"y":"start","sid":"x"}"#, &["y", "sid", "t"][..]),
            (r#"{"y":"start","sid":"x","t":1,"more":2}"#, &["y", "sid", "t"][..]),
            ("[1,2,3]", &["y", "sid", "t"][..]),
            ("[]", &[][..]),
            ("5", &[][..]),
            (r#""text""#, &[][..]),
            ("null", &[][..]),
            ("", &[][..]),
            ("{", &[][..]),
            ("{y:1}", &["y"][..]),
            (r#"{"y":1} {"y":2}"#, &["y"][..]),
        ] {
            assert!(exact(bad, names).is_none(), "{bad} {names:?}");
        }
    }
}
