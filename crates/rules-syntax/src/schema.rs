//! The JSON Schema (draft-07) of the rules file, generated from the table of keys: an editor that maps TOML to JSON
//! Schema (IntelliJ's TOML plugin does) completes and checks the keys by it. It states what JSON Schema can: the keys
//! of each table, their shapes, the fixed words, the characters of an id and a scope name, the constraints between
//! keys; the names a rule uses (unique ids, declared scopes, no cycle) are the reader's alone.

use crate::keys::{atoms, Constraint, Context, Shape, CONSTRAINTS};

/// The schema as a JSON document.
pub fn schema() -> String {
    let mut definitions = Vec::new();
    for ctx in contexts() {
        definitions.push((ctx.schema_name().to_string(), table(ctx)));
    }
    let root = Json::Object(vec![
        ("$schema".into(), Json::str("http://json-schema.org/draft-07/schema#")),
        ("$id".into(), Json::str("https://github.com/JetBrains/accio/rules.schema.json")),
        ("title".into(), Json::str("accio rules file (.accio/rules.toml)")),
        ("allOf".into(), Json::Array(vec![reference(Context::File)])),
        ("definitions".into(), Json::Object(definitions)),
    ]);
    let mut out = String::new();
    root.write(&mut out, 0);
    out.push('\n');
    out
}

/// The contexts that are tables, as the shapes reach them from the file's top level: a context no shape reaches has no
/// definition, and one a shape reaches always has. [`Context::Atom`] is a group of keys, not a table.
pub(crate) fn contexts() -> Vec<Context> {
    fn reached(shape: &Shape, out: &mut Vec<Context>) {
        match *shape {
            Shape::Table(ctx) | Shape::Tables(ctx) | Shape::Named(ctx) | Shape::ArrayOfTables(ctx) => {
                if !out.contains(&ctx) {
                    out.push(ctx);
                    for k in ctx.keys() {
                        reached(&k.shape, out);
                    }
                }
            }
            Shape::List(item) => reached(item, out),
            Shape::Or(alternatives) => alternatives.iter().for_each(|a| reached(a, out)),
            Shape::Str(_) | Shape::Strs(_) | Shape::Word(_) | Shape::Words(_) | Shape::True | Shape::Bool | Shape::Count(_) => {}
        }
    }
    let mut out = Vec::new();
    reached(&Shape::Table(Context::File), &mut out);
    out
}

fn reference(ctx: Context) -> Json {
    Json::Object(vec![("$ref".into(), Json::str(&format!("#/definitions/{}", ctx.schema_name())))])
}

fn required(keys: &[&str]) -> Json {
    Json::Object(vec![("required".into(), Json::Array(keys.iter().map(|k| Json::str(k)).collect()))])
}

fn table(ctx: Context) -> Json {
    let properties: Vec<(String, Json)> = ctx.keys().map(|k| {
        let mut value = shape(&k.shape);
        if let Json::Object(fields) = &mut value {
            fields.insert(0, ("description".into(), Json::str(k.doc)));
        }
        (k.key.to_string(), value)
    }).collect();
    let mut fields = vec![
        ("type".into(), Json::str("object")),
        ("properties".into(), Json::Object(properties)),
        ("additionalProperties".into(), Json::Bool(false)),
    ];
    let mut all = Vec::new();
    let mut needed = Vec::new();
    for (c, constraint) in CONSTRAINTS {
        if *c != ctx {
            continue;
        }
        match *constraint {
            Constraint::Required(field, _) => needed.push(Json::str(field.key())),
            Constraint::OneAtom => {
                let keys: Vec<&str> = atoms(ctx).collect();
                all.push(Json::Object(vec![("oneOf".into(), Json::Array(keys.iter().map(|k| required(&[k])).collect()))]));
            }
            Constraint::ExactlyOne(fields) => all.push(Json::Object(vec![("oneOf".into(), Json::Array(fields.iter().map(|f| required(&[f.key()])).collect()))])),
            Constraint::AtLeastOne(fields, _) => all.push(Json::Object(vec![("anyOf".into(), Json::Array(fields.iter().map(|f| required(&[f.key()])).collect()))])),
            Constraint::ExcludedByWord(field, word_key, word, _) => {
                let holds_word = Json::Object(vec![
                    ("required".into(), Json::Array(vec![Json::str(word_key.key())])),
                    ("properties".into(), Json::Object(vec![(word_key.key().to_string(), Json::Object(vec![("const".into(), Json::str(word()))]))])),
                ]);
                all.push(not_both(field, holds_word));
            }
            Constraint::Excludes(field, others, _) => {
                let any_other = Json::Object(vec![("anyOf".into(), Json::Array(others.iter().map(|o| required(&[o.key()])).collect()))]);
                all.push(not_both(field, any_other));
            }
        }
    }
    if !needed.is_empty() {
        fields.push(("required".into(), Json::Array(needed)));
    }
    if !all.is_empty() {
        fields.push(("allOf".into(), Json::Array(all)));
    }
    Json::Object(fields)
}

/// "Not the key together with what `other` asks."
fn not_both(field: crate::keys::Field, other: Json) -> Json {
    Json::Object(vec![("not".into(), Json::Object(vec![("allOf".into(), Json::Array(vec![required(&[field.key()]), other]))]))])
}

fn string(lang: crate::keys::Lang) -> Json {
    let mut fields = vec![("type".into(), Json::str("string"))];
    if let Some(set) = lang.charset() {
        fields.push(("pattern".into(), Json::str(&format!("^[{}]+$", set.class))));
    }
    Json::Object(fields)
}

fn one_or_list(item: Json) -> Json {
    Json::Object(vec![("anyOf".into(), Json::Array(vec![item.clone(), list(item)]))])
}

fn list(item: Json) -> Json {
    Json::Object(vec![("type".into(), Json::str("array")), ("items".into(), item), ("minItems".into(), Json::Int(1))])
}

fn shape(shape: &Shape) -> Json {
    match *shape {
        Shape::Str(lang) => string(lang),
        Shape::Strs(lang) => one_or_list(string(lang)),
        Shape::Word(set) => Json::Object(vec![("enum".into(), Json::Array(set.words().iter().map(|w| Json::str(w)).collect()))]),
        Shape::Words(set) => one_or_list(Json::Object(vec![("enum".into(), Json::Array(set.words().iter().map(|w| Json::str(w)).collect()))])),
        Shape::True => Json::Object(vec![("const".into(), Json::Bool(true))]),
        Shape::Bool => Json::Object(vec![("type".into(), Json::str("boolean"))]),
        Shape::Count(min) => Json::Object(vec![("type".into(), Json::str("integer")), ("minimum".into(), Json::Int(min as i64))]),
        Shape::Table(ctx) => reference(ctx),
        Shape::Tables(ctx) => one_or_list(reference(ctx)),
        Shape::List(item) => list(self::shape(item)),
        Shape::Or(alternatives) => Json::Object(vec![("anyOf".into(), Json::Array(alternatives.iter().map(self::shape).collect()))]),
        Shape::Named(ctx) => Json::Object(vec![
            ("type".into(), Json::str("object")),
            ("propertyNames".into(), string(crate::keys::Lang::ScopeName)),
            ("additionalProperties".into(), reference(ctx)),
        ]),
        Shape::ArrayOfTables(ctx) => Json::Object(vec![("type".into(), Json::str("array")), ("items".into(), reference(ctx))]),
    }
}

/// The JSON the schema is written in.
#[derive(Debug, Clone)]
enum Json {
    Bool(bool),
    Int(i64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn str(s: &str) -> Json {
        Json::Str(s.to_string())
    }

    fn write(&self, out: &mut String, depth: usize) {
        let indent = |out: &mut String, depth: usize| out.extend(std::iter::repeat_n("  ", depth));
        match self {
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(n) => out.push_str(&n.to_string()),
            Json::Str(s) => quote(out, s),
            Json::Array(items) if items.is_empty() => out.push_str("[]"),
            Json::Array(items) => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    indent(out, depth + 1);
                    item.write(out, depth + 1);
                    out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
                }
                indent(out, depth);
                out.push(']');
            }
            Json::Object(fields) if fields.is_empty() => out.push_str("{}"),
            Json::Object(fields) => {
                out.push_str("{\n");
                for (i, (key, value)) in fields.iter().enumerate() {
                    indent(out, depth + 1);
                    quote(out, key);
                    out.push_str(": ");
                    value.write(out, depth + 1);
                    out.push_str(if i + 1 < fields.len() { ",\n" } else { "\n" });
                }
                indent(out, depth);
                out.push('}');
            }
        }
    }
}

/// A JSON string: a quote and a backslash escaped by a backslash, a control character by its code.
fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
            out.push(c);
        } else if c.is_control() {
            out.push_str(&format!("\\u{:04x}", c as u32));
        } else {
            out.push(c);
        }
    }
    out.push('"');
}
