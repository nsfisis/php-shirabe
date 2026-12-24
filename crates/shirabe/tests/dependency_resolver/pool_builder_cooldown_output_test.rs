//! ref: composer/tests/Composer/Test/DependencyResolver/PoolBuilderCooldownOutputTest.php sha1:4e5b357671fb02cd4193f7c612498c4a992c2a40

use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::dependency_resolver::{CooldownPoolFilter, Request};
use shirabe::io::BufferIO;
use shirabe::package::{Link, PackageHandle};
use shirabe::policy::{CooldownPolicyConfig, list_policy_config};
use shirabe::repository::{ArrayRepository, RepositoryInterfaceHandle, RepositorySet};
use shirabe_php_shim::{date_create, substr_count};
use shirabe_semver::constraint::{MatchAllConstraint, SimpleConstraint};
use shirabe_symfony_console::output::output_interface;

fn date(date: impl AsRef<[u8]>) -> chrono::DateTime<chrono::FixedOffset> {
    date_create(date).unwrap()
}

/// The output of creating the pool.
fn create_pool(verbosity: i64, published_time_provided: bool) -> BString {
    let io = std::rc::Rc::new(BufferIO::new("", verbosity, None).unwrap());
    let now = date("2026-01-15T12:00:00+00:00");

    let old = PackageHandle::new("vendor/pkg".into(), "1.0.0.0".into(), "1.0.0".into());
    let new = PackageHandle::new("vendor/pkg".into(), "2.0.0.0".into(), "2.0.0".into());
    new.__set_replaces(IndexMap::from([(
        BString::from("vendor/replaced"),
        Link::new(
            "vendor/pkg".into(),
            "vendor/replaced".into(),
            SimpleConstraint::new("==", BString::from("2.0.0.0"), None).into(),
            Some(Link::TYPE_REPLACE.to_owned()),
            Some("2.0.0".into()),
        ),
    )]));
    let old_date = Some(date("2025-01-01T00:00:00+00:00"));
    let new_date = Some(date("2026-01-14T12:00:00+00:00"));
    if published_time_provided {
        old.set_published_date(old_date);
        new.set_published_date(new_date);
    } else {
        old.set_release_date(old_date);
        new.set_release_date(new_date);
    }

    let mut repository_set = RepositorySet::new(
        "stable",
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    repository_set
        .add_repository(RepositoryInterfaceHandle::new(
            ArrayRepository::new(vec![old.into(), new.into()]).unwrap(),
        ))
        .unwrap();

    let mut request = Request::new(None);
    request
        .require_name(
            BStr::new("vendor/pkg"),
            Some(MatchAllConstraint::new(None).into()),
        )
        .unwrap();

    let filter = CooldownPoolFilter::new(
        CooldownPolicyConfig::new(
            true,
            list_policy_config::AUDIT_IGNORE.to_owned(),
            IndexMap::new(),
            Some(7 * 24 * 3600),
        ),
        Some(now),
    );
    repository_set
        .create_pool(
            &mut request,
            io.clone(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            Some(filter),
        )
        .unwrap();

    io.get_output()
}

#[test]
fn test_withheld_summary_shown_at_default_verbosity_with_hint() {
    let output = create_pool(output_interface::VERBOSITY_NORMAL, true);

    assert!(
        output.contains_str(
            "1 package version(s) withheld by the cooldown policy (run with -vv to list them)."
        ),
        "{output:?}"
    );
    assert!(!output.contains_str("vendor/pkg (2.0.0)"), "{output:?}");
}

#[test]
fn test_withheld_versions_listed_at_very_verbose() {
    let output = create_pool(output_interface::VERBOSITY_VERY_VERBOSE, true);

    assert!(
        output.contains_str("1 package version(s) withheld by the cooldown policy:"),
        "{output:?}"
    );
    assert!(
        output.contains_str("  - vendor/pkg (2.0.0) published 2026-01-14T12:00:00+00:00"),
        "{output:?}"
    );
    // the withheld version is recorded under the replaced name too, but listed once
    assert_eq!(1, substr_count(&output, "  - "));
    assert!(!output.contains_str("vendor/replaced"), "{output:?}");
}

#[test]
fn test_no_warning_when_the_repository_provides_published_time() {
    let output = create_pool(output_interface::VERBOSITY_NORMAL, true);

    assert!(!output.contains_str("could not be verified"), "{output:?}");
}

#[test]
fn test_unverified_publication_dates_are_reported_per_repository() {
    let output = create_pool(output_interface::VERBOSITY_NORMAL, false);

    assert!(
        output.contains_str("The publication date of 2 package version(s) from array repo (defining 2 packages) could not be verified, the cooldown policy relied on the time field set by the package authors (run with -vv to list them)."),
        "{output:?}"
    );
    assert!(!output.contains_str("  - vendor/pkg (1.0.0)"), "{output:?}");
}

#[test]
fn test_unverified_publication_dates_listed_at_very_verbose() {
    let output = create_pool(output_interface::VERBOSITY_VERY_VERBOSE, false);

    assert!(
        output.contains_str("could not be verified, the cooldown policy relied on the time field set by the package authors:"),
        "{output:?}"
    );
    assert!(output.contains_str("  - vendor/pkg (1.0.0)"), "{output:?}");
    assert!(output.contains_str("  - vendor/pkg (2.0.0)"), "{output:?}");
}
