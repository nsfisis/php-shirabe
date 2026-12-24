//! ref: composer/tests/Composer/Test/Util/Http/ResponseWarningsTest.php sha1:1dace00eb2799efac5072d06738b8c1139e0eaba

use bstr::BString;
use indexmap::IndexMap;
use shirabe::io::BufferIO;
use shirabe::util::http::ResponseWarnings;
use shirabe_php_shim::{PHP_EOL, PhpMixed, bformat, json_decode_assoc};
use shirabe_symfony_console::output::VERBOSITY_NORMAL;

fn buffer_io() -> std::rc::Rc<BufferIO> {
    std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_NORMAL, None).unwrap())
}

fn array(json: serde_json::Value) -> IndexMap<BString, PhpMixed> {
    match json_decode_assoc(serde_json::to_vec(&json).unwrap()).unwrap() {
        PhpMixed::Array(array) => array,
        PhpMixed::List(list) if list.is_empty() => IndexMap::new(),
        _ => unreachable!(),
    }
}

#[test]
fn test_repeated_warnings_from_a_host_are_shown_once() {
    let io = buffer_io();
    let output = |url: &'static bstr::BStr, data: Option<&IndexMap<BString, PhpMixed>>| {
        ResponseWarnings::output(io.clone(), url, data).unwrap()
    };
    let rate_limited =
        array(serde_json::json!({ "warning": "Rate limited", "status": "error", "path": "/a" }));
    let other_path =
        array(serde_json::json!({ "path": "/b", "warning": "Rate limited", "status": "error" }));
    let slow_down = array(serde_json::json!({ "warning": "Slow down" }));
    let no_warning = array(serde_json::json!({ "status": "error" }));
    assert!(output("example.org".into(), Some(&rate_limited)));
    // the parts of the body which are not shown do not make a warning a different one
    assert!(output("example.org".into(), Some(&other_path)));
    // repository urls on the same host share the origin's entry
    assert!(output(
        "https://example.org/org-a".into(),
        Some(&rate_limited)
    ));
    assert!(output("other.org".into(), Some(&rate_limited)));
    assert!(output("https://other.org:8443".into(), Some(&rate_limited)));
    assert!(output("packagist.org".into(), Some(&rate_limited)));
    assert!(output(
        "https://repo.packagist.org".into(),
        Some(&rate_limited)
    ));
    assert!(output("example.org".into(), Some(&slow_down)));
    assert!(!output("example.org".into(), Some(&no_warning)));
    assert!(!output("example.org".into(), None));

    assert_eq!(
        bformat!(
            "<warning>Warning from example.org: Rate limited</warning>{PHP_EOL}\
            <warning>Warning from other.org: Rate limited</warning>{PHP_EOL}\
            <warning>Warning from https://other.org:8443: Rate limited</warning>{PHP_EOL}\
            <warning>Warning from packagist.org: Rate limited</warning>{PHP_EOL}\
            <warning>Warning from example.org: Slow down</warning>{PHP_EOL}"
        ),
        io.get_output()
    );

    // another IO does not show them again, until the state is reset
    let other_io = buffer_io();
    assert!(
        ResponseWarnings::output(other_io.clone(), "example.org", Some(&rate_limited)).unwrap()
    );
    assert_eq!("", other_io.get_output());
    ResponseWarnings::reset();
    assert!(
        ResponseWarnings::output(other_io.clone(), "example.org", Some(&rate_limited)).unwrap()
    );
    assert_eq!(
        bformat!("<warning>Warning from example.org: Rate limited</warning>{PHP_EOL}"),
        other_io.get_output()
    );
}

#[test]
fn test_output() {
    let io = buffer_io();
    assert!(!ResponseWarnings::output(io.clone(), "$URL", Some(&IndexMap::new())).unwrap());
    assert_eq!("", io.get_output());

    // warning/info keys present but filtered out by version constraints => nothing written
    assert!(
        !ResponseWarnings::output(
            io.clone(),
            "$URL",
            Some(&array(serde_json::json!({
                "warning": "old warning msg",
                "warning-versions": "<2.0",
                "warnings": [
                    { "message": "should not appear", "versions": "<2.2" },
                ],
            })))
        )
        .unwrap()
    );
    assert_eq!("", io.get_output());

    assert!(
        ResponseWarnings::output(
            io.clone(),
            "$URL",
            Some(&array(serde_json::json!({
                "warning": "old warning msg",
                "warning-versions": ">=2.0",
                "info": "old info msg",
                "info-versions": ">=2.0",
                "warnings": [
                    { "message": "should not appear", "versions": "<2.2" },
                    { "message": "visible warning", "versions": ">=2.2-dev" },
                ],
                "infos": [
                    { "message": "should not appear", "versions": "<2.2" },
                    { "message": "visible info", "versions": ">=2.2-dev" },
                ],
            })))
        )
        .unwrap()
    );

    // the <info> tag are consumed by the OutputFormatter, but not <warning> as that is not a default output format
    assert_eq!(
        bformat!(
            "<warning>Warning from $URL: old warning msg</warning>{PHP_EOL}Info from $URL: old info msg{PHP_EOL}<warning>Warning from $URL: visible warning</warning>{PHP_EOL}Info from $URL: visible info{PHP_EOL}"
        ),
        io.get_output()
    );
}
