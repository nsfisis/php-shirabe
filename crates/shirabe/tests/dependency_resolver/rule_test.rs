//! ref: composer/tests/Composer/Test/DependencyResolver/RuleTest.php sha1:5ad8a1d83914a991a8370b0ec264f94f44917c4c

use crate::test_case::get_package;
use bstr::BString;
use indexmap::IndexMap;
use shirabe::dependency_resolver::{
    GenericRule, Pool, RULE_LOCKED_FILTER_LIST_REMOVED, RULE_PACKAGE_REQUIRES, RULE_ROOT_REQUIRE,
    ReasonData, Request, Rule, RuleSet,
};
use shirabe::package::Link;
use shirabe::repository::RepositorySet;
use shirabe_php_shim::hash_raw;
use shirabe_semver::constraint::MatchAllConstraint;

fn root_require_reason() -> ReasonData {
    ReasonData::RootRequire {
        package_name: bstr::BString::default(),
        constraint: MatchAllConstraint::new(None).into(),
    }
}

fn generic_rule(literals: Vec<i64>) -> Rule {
    Rule::Generic(GenericRule::new(
        literals,
        RULE_ROOT_REQUIRE,
        root_require_reason(),
    ))
}

#[test]
fn test_get_hash() {
    let rule = generic_rule(vec![123]);

    let binary = hash_raw("xxh3", "123");
    let hash = i32::from_ne_bytes(binary[..4].try_into().unwrap()) as i64;

    assert_eq!(Some(hash), rule.get_hash().unwrap().as_int());
}

#[test]
fn test_equals_for_rules_with_different_hashes() {
    let rule = generic_rule(vec![1, 2]);
    let rule2 = generic_rule(vec![1, 3]);

    assert!(!rule.equals(&rule2));
}

#[test]
fn test_equals_for_rules_with_differ_literals_quantity() {
    let rule = generic_rule(vec![1, 12]);
    let rule2 = generic_rule(vec![1]);

    assert!(!rule.equals(&rule2));
}

#[test]
fn test_equals_for_rules_with_same_literals() {
    let rule = generic_rule(vec![1, 12]);
    let rule2 = generic_rule(vec![1, 12]);

    assert!(rule.equals(&rule2));
}

#[test]
fn test_set_and_get_type() {
    let mut rule = generic_rule(vec![]);
    rule.set_type(RuleSet::TYPE_REQUEST);

    assert_eq!(RuleSet::TYPE_REQUEST, rule.get_type());
}

#[test]
fn test_enable() {
    let mut rule = generic_rule(vec![]);
    rule.disable().unwrap();
    rule.enable();

    assert!(rule.is_enabled());
    assert!(!rule.is_disabled());
}

#[test]
fn test_disable() {
    let mut rule = generic_rule(vec![]);
    rule.enable();
    rule.disable().unwrap();

    assert!(rule.is_disabled());
    assert!(!rule.is_enabled());
}

#[test]
fn test_is_assertions() {
    let rule = generic_rule(vec![1, 12]);
    let rule2 = generic_rule(vec![1]);

    assert!(!rule.is_assertion());
    assert!(rule2.is_assertion());
}

// PHP mocks RepositorySet and Request with the constructor disabled; the RULE_PACKAGE_REQUIRES
// branch with a non-empty requires list never consults them, so real minimal instances suffice.
#[test]
fn test_pretty_string() {
    let p1 = get_package("foo", "2.1");
    let p2 = get_package("baz", "1.1");
    let mut pool = Pool::new(
        vec![p1.clone(), p2.clone()],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );

    let repository_set = RepositorySet::new(
        "stable",
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let request = Request::new(None);

    let empty_constraint = MatchAllConstraint::new(Some(BString::from("*")));

    let rule = Rule::Generic(GenericRule::new(
        vec![p1.get_id(), -p2.get_id()],
        RULE_PACKAGE_REQUIRES,
        ReasonData::Link(Link::new(
            BString::from("baz"),
            BString::from("foo"),
            empty_constraint.into(),
            None,
            Some(BString::from("*")),
        )),
    ));

    assert_eq!(
        "baz 1.1 relates to foo * -> satisfiable by foo[2.1].",
        rule.get_pretty_string(
            &repository_set,
            &request,
            &mut pool,
            false,
            &IndexMap::new(),
            &vec![],
        )
        .unwrap()
    );
}

#[test]
fn test_get_required_package_for_locked_filter_list_removed_rule() {
    let package = get_package("vendor/malware", "1.0");
    let rule = Rule::Generic(GenericRule::new(
        vec![],
        RULE_LOCKED_FILTER_LIST_REMOVED,
        ReasonData::Fixed { package },
    ));

    assert_eq!(
        Some(BString::from("vendor/malware")),
        rule.get_required_package()
    );
}

// PHP mocks RepositorySet and Request with the constructor disabled; the
// RULE_LOCKED_FILTER_LIST_REMOVED branch never consults them, so real minimal instances suffice.
#[test]
fn test_pretty_string_for_locked_filter_list_removed_rule() {
    let package = get_package("vendor/malware", "1.0");
    let mut pool = Pool::new(
        vec![package.clone()],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let repository_set = RepositorySet::new(
        "stable",
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let request = Request::new(None);

    let rule = Rule::Generic(GenericRule::new(
        vec![],
        RULE_LOCKED_FILTER_LIST_REMOVED,
        ReasonData::Fixed { package },
    ));

    assert_eq!(
        "vendor/malware 1.0 was removed by a dependency policy (e.g. malware) and cannot be installed.",
        rule.get_pretty_string(
            &repository_set,
            &request,
            &mut pool,
            false,
            &IndexMap::new(),
            &vec![],
        )
        .unwrap()
    );
}
