//! Tree mode (`parse_tree`): expected values are what fast-xml-parser 4.5.7 printed (`JSON.stringify` of
//! `new XMLParser({ignoreAttributes: false, attributeNamePrefix: "@_", processEntities: false,
//! parseAttributeValue: false, trimValues: true, isArray}).parse(text)`, `parseTagValue: false`).
use super::js::u;
use super::*;

fn json(v: &XmlValue, out: &mut String) {
    match v {
        XmlValue::Str(s) => out.push_str(&serde_json::to_string(s).unwrap()),
        XmlValue::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json(item, out);
            }
            out.push(']');
        }
        XmlValue::Object(o) => {
            out.push('{');
            for (i, (k, item)) in o.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap());
                out.push(':');
                json(item, out);
            }
            out.push('}');
        }
    }
}

fn vmd_array(name: &str) -> bool {
    matches!(name, "SLOT" | "VARIANT_MESH" | "VARIANT_MESH_REFERENCE")
}

fn tree(text: &str, vmd: bool) -> Result<String, String> {
    let is_array: &dyn Fn(&str) -> bool = if vmd { &vmd_array } else { &|_| false };
    parse_tree(text, is_array).map(|v| {
        let mut out = String::new();
        json(&v, &mut out);
        out
    })
}

const CASES: &[(&str, &str, bool, Result<&str, &str>)] = &[
    ("vmd_tree", "<VARIANT_MESH model=\"a.wsmodel\"><SLOT name=\"x\"><VARIANT_MESH model=\"b\"/><VARIANT_MESH_REFERENCE definition=\"c\"/></SLOT><SLOT name=\"y\"/></VARIANT_MESH>", true, Ok("{\"VARIANT_MESH\":[{\"SLOT\":[{\"VARIANT_MESH\":[{\"@_model\":\"b\"}],\"VARIANT_MESH_REFERENCE\":[{\"@_definition\":\"c\"}],\"@_name\":\"x\"},{\"@_name\":\"y\"}],\"@_model\":\"a.wsmodel\"}]}")),
    ("group_order", "<r><a/><b/><a x=\"1\"/><c>t</c></r>", false, Ok("{\"r\":{\"a\":[\"\",{\"@_x\":\"1\"}],\"b\":\"\",\"c\":\"t\"}}")),
    ("cdata_in_attribute", "<r a=\"<![CDATA[x]]>\"/>", false, Ok("{\"r\":{\"@_a\":\"<![CDATA[x]]>\"}}")),
    ("doctype_entities_not_expanded", "<!DOCTYPE r [<!ENTITY geo \"G\">]><r a=\"&geo; &amp;\">&geo; &lt;</r>", false, Ok("{\"r\":{\"#text\":\"&geo; &lt;\",\"@_a\":\"&geo; &amp;\"}}")),
    ("duplicate_attribute", "<r a=\"1\" a=\"2\" b=\"3\"/>", false, Ok("{\"r\":{\"@_a\":\"2\",\"@_b\":\"3\"}}")),
    ("attribute_without_value", "<r a b=\"1\" c/>", false, Ok("{\"r\":{\"@_b\":\"1\"}}")),
    ("unclosed_tag", "<r><a x=\"1\">", false, Ok("{\"r\":{\"a\":{\"@_x\":\"1\"}}}")),
    ("two_roots", "<VARIANT_MESH model=\"1\"/><VARIANT_MESH model=\"2\"/>", true, Ok("{\"VARIANT_MESH\":[{\"@_model\":\"1\"},{\"@_model\":\"2\"}]}")),
    ("empty_root", "<VARIANT_MESH/>", true, Ok("{\"VARIANT_MESH\":[\"\"]}")),
    ("crlf", "<r>\r\n<a>x\r\ny</a>\r\n</r>", false, Ok("{\"r\":{\"a\":\"x\\ny\"}}")),
    ("comments_and_declaration", "<?xml version=\"1.0\" encoding=\"UTF-8\"?><!-- c --><r><!-- d -->t<!-- e -->u</r>", false, Ok("{\"?xml\":{\"@_version\":\"1.0\",\"@_encoding\":\"UTF-8\"},\"r\":\"tu\"}")),
    ("text_fragments", "<r>t.dds<a/>u.dds</r>", false, Ok("{\"r\":{\"a\":\"\",\"#text\":\"t.ddsu.dds\"}}")),
    ("text_with_attributes", "<r x=\"1\">hi</r>", false, Ok("{\"r\":{\"#text\":\"hi\",\"@_x\":\"1\"}}")),
    ("attribute_trim_and_entities", "<r a=\"  &amp;  \" b='q' c = \"w\"/>", false, Ok("{\"r\":{\"@_a\":\"&amp;\",\"@_b\":\"q\",\"@_c\":\"w\"}}")),
    ("unterminated_attribute", "<r a=\"x b=\"y\"/>", false, Err("Cannot read properties of undefined (reading 'tagName')")),
    ("integer_like_tags", "<r><b/><2/><1/><01/></r>", false, Ok("{\"r\":{\"1\":\"\",\"2\":\"\",\"b\":\"\",\"01\":\"\"}}")),
    ("proto_tag", "<r><__proto__>x</__proto__></r>", false, Ok("{\"r\":{\"#__proto__\":\"x\"}}")),
    ("cdata_text", "<r><![CDATA[ a <b> ]]>x</r>", false, Ok("{\"r\":\" a <b> x\"}")),
    ("cdata_empty", "<r><![CDATA[]]></r>", false, Ok("{\"r\":\"\"}")),
    ("empty_document", "", false, Ok("{}")),
    ("text_only_root", "hello", false, Ok("{}")),
    ("self_closing_with_space", "<r><a b=\"1\" /><c /></r>", false, Ok("{\"r\":{\"a\":{\"@_b\":\"1\"},\"c\":\"\"}}")),
    ("array_attribute", "<r SLOT=\"x\"/>", true, Ok("{\"r\":{\"@_SLOT\":\"x\"}}")),
    ("nested_arrays", "<SLOT><SLOT/></SLOT>", true, Ok("{\"SLOT\":[{\"SLOT\":[\"\"]}]}")),
    ("hash_text_tag", "<#text/>", false, Ok("{\"#text\":[]}")),
    ("unclosed_comment", "<r><!-- x", false, Err("Comment is not closed.")),
    ("unclosed_closing_tag", "<r></r", false, Err("Closing Tag is not closed.")),
    ("unclosed_pi", "<?xml version=\"1\"", false, Err("Pi Tag is not closed.")),
    ("unclosed_cdata", "<r><![CDATA[x</r>", false, Err("CDATA is not closed.")),
    ("unclosed_open_tag", "<r a=\"1\"", false, Err("Cannot read properties of undefined (reading 'tagName')")),
    ("extra_close_then_tag", "<a/></b>x<c/>", false, Err("Cannot read properties of undefined (reading 'addChild')")),
    ("extra_close_then_pi", "<a/></b>x<?p?>", false, Err("Cannot read properties of undefined (reading 'child')")),
    ("extra_close_then_cdata", "</b>x<![CDATA[y]]>", false, Err("Cannot read properties of undefined (reading 'child')")),
    ("doctype_external_entity", "<!DOCTYPE r [<!ENTITY e SYSTEM \"x\">]><r/>", false, Err("External entities are not supported")),
    ("doctype_parameter_entity", "<!DOCTYPE r [<!ENTITY % e \"x\">]><r/>", false, Err("Invalid entity name %")),
    ("doctype_bad_entity_name", "<!DOCTYPE r [<!ENTITY 1x \"x\">]><r/>", false, Err("Invalid entity name 1x")),
    ("doctype_entity_unquoted", "<!DOCTYPE r [<!ENTITY e x>]><r/>", false, Err("Expected quoted string, found \"x\"")),
    ("doctype_entity_unterminated", "<!DOCTYPE r [<!ENTITY e \"x>]><r/>", false, Err("Unterminated entity value")),
    ("doctype_unclosed", "<!DOCTYPE r [<!ENTITY e \"x\">]", false, Err("Unclosed DOCTYPE")),
    ("doctype_invalid_member", "<!DOCTYPE r [<!FOO>]><r/>", false, Err("Invalid DOCTYPE")),
    ("doctype_bad_keyword", "<!DOCXYPE r><r/>", false, Err("Invalid Tag instead of DOCTYPE")),
    ("doctype_element_bad", "<!DOCTYPE r [<!ELEMENT r x>]><r/>", false, Err("Invalid Element Expression, found \"x\"")),
    ("doctype_element_unterminated", "<!DOCTYPE r [<!ELEMENT r (a>]><r/>", false, Err("Unterminated content model")),
    ("doctype_notation_bad", "<!DOCTYPE r [<!NOTATION n FOO \"x\">]><r/>", false, Err("Expected SYSTEM or PUBLIC, found \"FOO \"X\"")),
    ("doctype_notation_system_empty", "<!DOCTYPE r [<!NOTATION n SYSTEM \"\">]><r/>", false, Err("Missing mandatory system identifier for SYSTEM notation")),
    ("doctype_ok_everything", "<!DOCTYPE r [<!ELEMENT r ANY><!ATTLIST r a CDATA #IMPLIED><!NOTATION n PUBLIC \"p\" \"s\"><!-- c --><!ENTITY e \"v\">]><r a=\"1\"/>", false, Ok("{\"r\":{\"@_a\":\"1\"}}")),
    ("unicode", "<r a=\"é变\">Ωmega 😀</r>", false, Ok("{\"r\":{\"#text\":\"Ωmega 😀\",\"@_a\":\"é变\"}}")),
];

#[test]
fn tree_mode_matches_fast_xml_parser() {
    for (name, input, vmd, expected) in CASES {
        let got = tree(input, *vmd);
        let want = expected.map(str::to_string).map_err(str::to_string);
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn tree_mode_limits() {
    let deep = |n: usize| format!("{}{}", "<a>".repeat(n), "</a>".repeat(n));
    assert!(tree(&deep(101), false).is_ok());
    assert_eq!(tree(&deep(102), false), Err("Maximum nested tags exceeded".to_string()));
    // `processEntities: false` lifts the 10000 character entity limit that the validator-side parser enforces.
    let big = format!("<!DOCTYPE r [<!ENTITY big \"{}\">]><r>&big;</r>", "x".repeat(20000));
    assert_eq!(tree(&big, false), Ok("{\"r\":\"&big;\"}".to_string()));
    assert_eq!(collect(Kind::Xml, &u(&big)), CollectOutcome::Throws);
}

#[test]
fn tree_mode_keeps_collect_results() {
    // The callback mode is untouched by the tree mode: same values for the same text.
    let text = "<VARIANT_MESH model=\"a.wsmodel\"><SLOT name=\"s\"><VARIANT_MESH_REFERENCE definition=\"b.variantmeshdefinition\"/></SLOT></VARIANT_MESH>";
    let CollectOutcome::Values(values) = collect(Kind::Vmd, &u(text)) else { panic!("collect threw") };
    let values: Vec<String> = values.iter().map(|v| String::from_utf16_lossy(v)).collect();
    assert_eq!(values, ["a.wsmodel", "b.variantmeshdefinition"]);
}
