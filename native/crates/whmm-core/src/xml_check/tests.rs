use super::js::u;
use super::*;

fn s(v: &[u16]) -> String {
    String::from_utf16_lossy(v)
}

fn err(text: &str, allow_boolean: bool) -> (String, String, u32, Option<u32>) {
    match validate(&u(text), allow_boolean) {
        ValidateOutcome::Invalid(e) => (e.code.to_string(), s(&e.msg), e.line, e.col),
        other => panic!("expected an error for {text:?}, got {other:?}"),
    }
}

fn ok(text: &str) {
    assert_eq!(validate(&u(text), true), ValidateOutcome::Valid, "{text:?}");
}

fn vals(kind: Kind, text: &str) -> Option<Vec<String>> {
    match collect(kind, &u(text)) {
        CollectOutcome::Values(v) => Some(v.iter().map(|x| s(x)).collect()),
        CollectOutcome::Throws => None,
    }
}

#[test]
fn validator_error_messages() {
    let cases: &[(&str, &str, &str, u32, Option<u32>)] = &[
        ("", "InvalidXml", "Start tag expected.", 1, None),
        ("<a>", "InvalidTag", "Unclosed tag 'a'.", 1, Some(1)),
        ("<a><b>", "InvalidXml", "Invalid '[    \"a\",    \"b\"]' found.", 1, Some(1)),
        ("<a></b>", "InvalidTag", "Expected closing tag 'a' (opened in line 1, col 1) instead of closing tag 'b'.", 1, Some(4)),
        ("</a>", "InvalidTag", "Closing tag 'a' has not been opened.", 1, Some(1)),
        ("<a></a x>", "InvalidTag", "Closing tag 'a' can't have attributes or invalid starting.", 1, Some(4)),
        ("<a></a", "InvalidTag", "Closing tag 'a' doesn't have proper closing.", 1, Some(7)),
        ("< a/>", "InvalidTag", "Invalid space after '<'.", 1, Some(2)),
        ("<1a/>", "InvalidTag", "Tag '1a' is an invalid name.", 1, Some(4)),
        ("<a b=\"x/>", "InvalidAttr", "Attributes for 'a' have open quote.", 1, Some(3)),
        ("<a b=\"1\"c=\"2\"/>", "InvalidAttr", "Attribute 'c' has no space in starting.", 1, Some(9)),
        ("<a b=/>", "InvalidAttr", "Attribute 'b' is without value.", 1, Some(4)),
        ("<a b=\"1\" b=\"2\"/>", "InvalidAttr", "Attribute 'b' is repeated.", 1, Some(10)),
        ("<a 1b=\"1\"/>", "InvalidAttr", "Attribute '1b' is an invalid name.", 1, Some(4)),
        ("<a/><b>", "InvalidTag", "Unclosed tag 'b'.", 1, Some(5)),
        ("<a></a><b></b>", "InvalidXml", "Multiple possible root nodes found.", 1, Some(10)),
        ("<a></a>x", "InvalidXml", "Extra text at the end", 1, Some(8)),
        ("<a>&;</a>", "InvalidChar", "char '&' is not expected.", 1, Some(4)),
        ("x<a/>", "InvalidChar", "char 'x' is not expected.", 1, Some(1)),
        ("\n <?xml version=\"1.0\"?><a/>", "InvalidXml", "XML declaration allowed only at the start of the document.", 2, Some(7)),
        ("<a>\r\n\t<b></c></a>", "InvalidTag", "Expected closing tag 'b' (opened in line 2, col 2) instead of closing tag 'c'.", 2, Some(5)),
    ];
    for (text, code, msg, line, col) in cases {
        let got = err(text, true);
        assert_eq!((got.0.as_str(), got.1.as_str(), got.2, got.3), (*code, *msg, *line, *col), "{text:?}");
    }
    let (_, msg, _, _) = err("<a b/>", false);
    assert_eq!(msg, "boolean attribute 'b' is not allowed.");
    ok("<a b/>");
    // unpaired surrogate survives in the message
    let mut t = u("<a");
    t.push(0xD800);
    t.extend(u("/>"));
    match validate(&t, true) {
        ValidateOutcome::Invalid(e) => assert!(e.msg.contains(&0xD800)),
        o => panic!("{o:?}"),
    }
}

#[test]
fn validator_accepts_constructs() {
    ok("\u{feff}<?xml version=\"1.0\"?><a><!-- c --><![CDATA[ <x> ]]><b c='1'/>&amp;&#x41;&#65;&#;</a>");
    ok("<!DOCTYPE a [<!ENTITY e \"v\">]><a>&e;</a>");
    ok("<a/>&abc");
    ok("<a/><b/>");
}

#[test]
fn object_prototype_names_are_ordinary_attributes() {
    // S1b-3a: no JS-quirk emulation. The JS validator throws on the first and finds no duplicate in the second.
    assert_eq!(validate(&u("<a hasOwnProperty=\"1\" b=\"2\"/>"), true), ValidateOutcome::Valid);
    assert_eq!(check_file(Kind::Xml, &u("<a hasOwnProperty=\"1\" b=\"2\"/>")), FileCheck::default());
    match validate(&u("<a hasOwnProperty=\"1\" hasOwnProperty=\"2\"/>"), true) {
        ValidateOutcome::Invalid(e) => assert_eq!(s(&e.msg), "Attribute 'hasOwnProperty' is repeated."),
        o => panic!("{o:?}"),
    }
    match validate(&u("<a __proto__=\"1\" __proto__=\"2\"/>"), true) {
        ValidateOutcome::Invalid(e) => assert_eq!(s(&e.msg), "Attribute '__proto__' is repeated."),
        o => panic!("{o:?}"),
    }
    let r = check_file(Kind::Xml, &u("<a hasOwnProperty=\"1\" b=\"2\" b=\"3\"/>"));
    assert_eq!(s(&r.error.unwrap().msg), "Attribute 'b' is repeated.");
}

#[test]
fn check_file_fallthrough_and_roots() {
    // boolean attribute: strict parse throws, allowBoolean validation passes
    let r = check_file(Kind::Wsmodel, &u("<a b><material>m</material></a>"));
    assert_eq!(r, FileCheck::default());
    // multiple roots are not reported
    assert_eq!(check_file(Kind::Xml, &u("<a></a><b></b>")), FileCheck::default());
    let r = check_file(Kind::Xml, &u("<a>"));
    assert_eq!(s(&r.error.unwrap().msg), "Unclosed tag 'a'.");
}

#[test]
fn collect_vmd_attributes() {
    let v = vals(Kind::Vmd, "<v><m model=\" a&amp;b \" definition='d'/><n model=\"\"/><o other=\"x\"/></v>").unwrap();
    assert_eq!(v, vec!["a&b", "d", ""]);
    // PI attributes are collected too
    assert_eq!(vals(Kind::Vmd, "<?x model=\"p\"?><v/>").unwrap(), vec!["p"]);
}

#[test]
fn collect_wsmodel_and_material_text() {
    let v = vals(Kind::Wsmodel, "<m><material>  a.mat \n</material><geometry><![CDATA[ g ]]></geometry><x>no</x></m>").unwrap();
    assert_eq!(v, vec!["a.mat", " g "]);
    let m = "<m><shader>s</shader><source>MASK_PATH</source><source>commontextures/default_black.dds</source>\
             <source>x/test_mask.dds</source><source>ok.dds</source></m>";
    assert_eq!(vals(Kind::Material, m).unwrap(), vec!["s", "ok.dds"]);
}

#[test]
fn entities_default_and_doctype() {
    let t = "<!DOCTYPE m [<!ENTITY p \"a/b\"><!ENTITY q \"[$$$1]\"><!ENTITY bad \"&amp;\">]><m><material>&p;&q;&bad;&lt;&#60;&#x3C;&#x3c;&amp;lt;</material></m>";
    // $& -> &q; itself, $$ -> $; &bad; is not registered; &#x3c; stays; &amp;lt; -> &lt;
    assert_eq!(vals(Kind::Wsmodel, t).unwrap(), vec!["a/b[$$1]&bad;<<<&#x3c;&lt;"]);
    // &amp; last: &amp;#60; does not become <
    assert_eq!(vals(Kind::Wsmodel, "<m><material>&amp;#60;</material></m>").unwrap(), vec!["&#60;"]);
}

#[test]
fn parser_throw_conditions() {
    assert!(vals(Kind::Wsmodel, "<!DOCTYPE m [<!FOO>]><m/>").is_none());
    assert!(vals(Kind::Wsmodel, "<!DOCTYPE m [<!ENTITY e SYSTEM \"x\">]><m/>").is_none());
    assert!(vals(Kind::Wsmodel, "<!DOCTYPE m [<!ENTITY e \"v\"]><m/>").is_none());
    assert!(vals(Kind::Wsmodel, "<!DOCTYPE m [<!ENTITY 1e \"v\">]><m/>").is_none());
    assert!(vals(Kind::Wsmodel, "<!DOCTYPE m [<!ELEMENT m EMPTY><!ATTLIST m a CDATA #IMPLIED><!NOTATION n SYSTEM \"x\">]><m/>").is_some());
    // nesting limit: 101 open tags are fine, 102 throw
    let nest = |n: usize| format!("{}{}", "<a>".repeat(n), "</a>".repeat(n));
    assert!(vals(Kind::Wsmodel, &nest(101)).is_some());
    assert!(vals(Kind::Wsmodel, &nest(102)).is_none());
    // entity expansion limit (1000 total)
    let many = format!("<m><material>{}</material></m>", "&lt;".repeat(1001));
    assert!(vals(Kind::Wsmodel, &many).is_none());
    let ok = format!("<m><material>{}</material></m>", "&lt;".repeat(1000));
    assert!(vals(Kind::Wsmodel, &ok).is_some());
    // a sibling after a `hasOwnProperty` tag is ordinary (the JS `compress` TypeError is not reproduced)
    assert!(vals(Kind::Wsmodel, "<m><hasOwnProperty/><toString/></m>").is_some());
    assert!(vals(Kind::Wsmodel, "<m><hasOwnProperty/><x/></m>").is_some());
    assert_eq!(
        vals(Kind::Wsmodel, "<m><hasOwnProperty/><material>a</material><toString/></m>").unwrap(),
        vec!["a"]
    );
}

#[test]
fn comments_pi_cdata_and_crlf() {
    let t = "\u{feff}<?xml version=\"1.0\"?>\r\n<m>\r\n<!-- <material>c</material> -->\r\n<material>\r\n a\r\n b </material><?pi x?><geometry/></m>";
    assert_eq!(vals(Kind::Wsmodel, t).unwrap(), vec!["a\n b"]);
}

#[test]
fn lone_surrogates_are_lossless() {
    let mut t = u("<m><material>a");
    t.push(0xDC00);
    t.extend(u("b</material></m>"));
    match collect(Kind::Wsmodel, &t) {
        CollectOutcome::Values(v) => {
            let mut want = u("a");
            want.push(0xDC00);
            want.push(b'b' as u16);
            assert_eq!(v, vec![want]);
        }
        o => panic!("{o:?}"),
    }
}

#[test]
fn trim_and_name_classes() {
    use super::js::*;
    for c in [0x09, 0x0B, 0x0C, 0xA0, 0x1680, 0x2000, 0x200A, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000, 0xFEFF] {
        assert!(is_space(c), "{c:x}");
    }
    assert!(!is_space(0x180E) && !is_space(0x200B) && !is_space(0x85));
    assert!(is_name(&u("a:b-c.d1")) && !is_name(&u("1a")) && !is_name(&[]) && !is_name(&[0xD800]));
}
