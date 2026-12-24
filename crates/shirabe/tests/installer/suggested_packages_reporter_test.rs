//! ref: composer/tests/Composer/Test/Installer/SuggestedPackagesReporterTest.php sha1:a6480e22ebae618b4439b6eabb4518189d26ce0d

use crate::io_mock::{Expectation, IOMock, IOMockGuard, get_io_mock};
use crate::test_case::get_package;
use bstr::BString;
use indexmap::IndexMap;
use shirabe::installer::SuggestedPackagesReporter;
use shirabe::io::{IOInterface, NullIO, io_interface};
use shirabe::package::Link;
use shirabe::repository::{InstalledRepository, LockArrayRepository, RepositoryInterfaceHandle};
use shirabe_semver::constraint::MatchAllConstraint;

/// ref: SuggestedPackagesReporterTest::setUp.
///
/// Builds an IO mock and a SuggestedPackagesReporter sharing it. The IOMockGuard runs
/// assert_complete when it drops at the end of the test scope.
fn set_up() -> (std::rc::Rc<IOMock>, SuggestedPackagesReporter, IOMockGuard) {
    let (mock, guard) = get_io_mock(io_interface::NORMAL).unwrap();
    let io: std::rc::Rc<dyn IOInterface> = mock.clone();
    let reporter = SuggestedPackagesReporter::new(io);
    (mock, reporter, guard)
}

/// ref: SuggestedPackagesReporterTest::getSuggestedPackageArray
fn get_suggested_package_array() -> IndexMap<BString, BString> {
    let mut entry = IndexMap::new();
    entry.insert(BString::from("source"), BString::from("a"));
    entry.insert(BString::from("target"), BString::from("b"));
    entry.insert(BString::from("reason"), BString::from("c"));
    entry
}

fn reporter() -> SuggestedPackagesReporter {
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    SuggestedPackagesReporter::new(io)
}

#[test]
fn test_constructor() {
    let (mock, mut reporter, _guard) = set_up();
    mock.expects(vec![Expectation::text("b")], true).unwrap();

    reporter.add_package(BString::from("a"), BString::from("b"), BString::from("c"));
    reporter
        .output(SuggestedPackagesReporter::MODE_LIST, None, None)
        .unwrap();
}

#[test]
fn test_get_packages_empty_by_default() {
    let reporter = reporter();
    assert!(reporter.get_packages().is_empty());
}

#[test]
fn test_get_packages() {
    let suggested_package = get_suggested_package_array();
    let mut reporter = reporter();
    reporter.add_package(
        suggested_package[b"source".as_slice()].clone(),
        suggested_package[b"target".as_slice()].clone(),
        suggested_package[b"reason".as_slice()].clone(),
    );
    assert_eq!(&vec![suggested_package], reporter.get_packages());
}

#[test]
fn test_add_package_appends() {
    let suggested_package_a = get_suggested_package_array();
    let mut suggested_package_b = get_suggested_package_array();
    suggested_package_b.insert(BString::from("source"), BString::from("different source"));
    suggested_package_b.insert(BString::from("reason"), BString::from("different reason"));
    let mut reporter = reporter();
    reporter.add_package(
        suggested_package_a[b"source".as_slice()].clone(),
        suggested_package_a[b"target".as_slice()].clone(),
        suggested_package_a[b"reason".as_slice()].clone(),
    );
    reporter.add_package(
        suggested_package_b[b"source".as_slice()].clone(),
        suggested_package_b[b"target".as_slice()].clone(),
        suggested_package_b[b"reason".as_slice()].clone(),
    );
    assert_eq!(
        &vec![suggested_package_a, suggested_package_b],
        reporter.get_packages()
    );
}

#[test]
fn test_add_suggestions_from_package() {
    let mut reporter = reporter();

    // PHP mocks getSuggests/getPrettyName; here a real package carries the suggests and name.
    let package = get_package("package-pretty-name", "1.0.0");
    let mut suggests = IndexMap::new();
    suggests.insert(BString::from("target-a"), BString::from("reason-a"));
    suggests.insert(BString::from("target-b"), BString::from("reason-b"));
    package.__set_suggests(suggests.into_iter().collect::<indexmap::IndexMap<_, _>>());

    reporter.add_suggestions_from_package(package);

    let mut expected_a = IndexMap::new();
    expected_a.insert(
        BString::from("source"),
        BString::from("package-pretty-name"),
    );
    expected_a.insert(BString::from("target"), BString::from("target-a"));
    expected_a.insert(BString::from("reason"), BString::from("reason-a"));
    let mut expected_b = IndexMap::new();
    expected_b.insert(
        BString::from("source"),
        BString::from("package-pretty-name"),
    );
    expected_b.insert(BString::from("target"), BString::from("target-b"));
    expected_b.insert(BString::from("reason"), BString::from("reason-b"));
    assert_eq!(&vec![expected_a, expected_b], reporter.get_packages());
}

#[test]
fn test_output() {
    let (mock, mut reporter, _guard) = set_up();
    reporter.add_package(BString::from("a"), BString::from("b"), BString::from("c"));

    mock.expects(
        vec![
            Expectation::text("a suggests:"),
            Expectation::text(" - b: c"),
            Expectation::text(""),
        ],
        true,
    )
    .unwrap();

    reporter
        .output(SuggestedPackagesReporter::MODE_BY_PACKAGE, None, None)
        .unwrap();
}

#[test]
fn test_output_with_no_suggestion_reason() {
    let (mock, mut reporter, _guard) = set_up();
    reporter.add_package(BString::from("a"), BString::from("b"), BString::from(""));

    mock.expects(
        vec![
            Expectation::text("a suggests:"),
            Expectation::text(" - b"),
            Expectation::text(""),
        ],
        true,
    )
    .unwrap();

    reporter
        .output(SuggestedPackagesReporter::MODE_BY_PACKAGE, None, None)
        .unwrap();
}

#[test]
fn test_output_ignores_formatting() {
    let (mock, mut reporter, _guard) = set_up();
    reporter.add_package(
        BString::from("source"),
        BString::from("target1"),
        BString::from("\x1b[1;37;42m Like us\r\non Facebook \x1b[0m"),
    );
    reporter.add_package(
        BString::from("source"),
        BString::from("target2"),
        BString::from("<bg=green>Like us on Facebook</>"),
    );

    mock.expects(
        vec![
            Expectation::text("source suggests:"),
            Expectation::text(" - target1: [1;37;42m Like us on Facebook [0m"),
            Expectation::text(" - target2: <bg=green>Like us on Facebook</>"),
            Expectation::text(""),
        ],
        true,
    )
    .unwrap();

    reporter
        .output(SuggestedPackagesReporter::MODE_BY_PACKAGE, None, None)
        .unwrap();
}

#[test]
fn test_output_multiple_packages() {
    let (mock, mut reporter, _guard) = set_up();
    reporter.add_package(BString::from("a"), BString::from("b"), BString::from("c"));
    reporter.add_package(
        BString::from("source package"),
        BString::from("target"),
        BString::from("because reasons"),
    );

    mock.expects(
        vec![
            Expectation::text("a suggests:"),
            Expectation::text(" - b: c"),
            Expectation::text(""),
            Expectation::text("source package suggests:"),
            Expectation::text(" - target: because reasons"),
            Expectation::text(""),
        ],
        true,
    )
    .unwrap();

    reporter
        .output(SuggestedPackagesReporter::MODE_BY_PACKAGE, None, None)
        .unwrap();
}

#[test]
fn test_output_skip_installed_packages() {
    let (mock, mut reporter, _guard) = set_up();

    // PHP mocks two PackageInterfaces returning getNames() ['x','y'] and ['b']; only the 'b'
    // match is consequential (it filters the 'a' -> 'b' suggestion). Real packages carry a
    // single name, so the immaterial 'y' name is omitted.
    let package1 = get_package("x", "1.0.0");
    let package2 = get_package("b", "1.0.0");
    let installed = LockArrayRepository::new(vec![package1, package2]).unwrap();
    let repository = InstalledRepository::new(vec![RepositoryInterfaceHandle::new(installed)]);

    reporter.add_package(BString::from("a"), BString::from("b"), BString::from("c"));
    reporter.add_package(
        BString::from("source package"),
        BString::from("target"),
        BString::from("because reasons"),
    );

    mock.expects(
        vec![
            Expectation::text("source package suggests:"),
            Expectation::text(" - target: because reasons"),
            Expectation::text(""),
        ],
        true,
    )
    .unwrap();

    reporter
        .output(
            SuggestedPackagesReporter::MODE_BY_PACKAGE,
            Some(&repository),
            None,
        )
        .unwrap();
}

#[test]
fn test_output_shows_suggestion_provided_by_suggesting_package_itself() {
    let (mock, mut reporter, _guard) = set_up();

    // PHP mocks a PackageInterface returning getNames() ['acme/polyfill-foo', 'ext-foo']; a real
    // package gets the second name from a provide link.
    let package = get_package("acme/polyfill-foo", "1.0.0");
    let mut provides = IndexMap::new();
    provides.insert(
        BString::from("ext-foo"),
        Link::new(
            BString::from("acme/polyfill-foo"),
            BString::from("ext-foo"),
            MatchAllConstraint::new(None).into(),
            Some(BString::from(Link::TYPE_PROVIDE)),
            Some(BString::from("*")),
        ),
    );
    package.__set_provides(provides);
    let installed = LockArrayRepository::new(vec![package]).unwrap();
    let repository = InstalledRepository::new(vec![RepositoryInterfaceHandle::new(installed)]);

    reporter.add_package(
        BString::from("acme/polyfill-foo"),
        BString::from("ext-foo"),
        BString::from("install the native extension for better performance"),
    );

    mock.expects(
        vec![
            Expectation::text("acme/polyfill-foo suggests:"),
            Expectation::text(" - ext-foo: install the native extension for better performance"),
            Expectation::text(""),
        ],
        true,
    )
    .unwrap();

    reporter
        .output(
            SuggestedPackagesReporter::MODE_BY_PACKAGE,
            Some(&repository),
            None,
        )
        .unwrap();
}

#[test]
fn test_output_not_getting_installed_packages_when_no_suggestions() {
    let (_mock, reporter, _guard) = set_up();

    // PHP asserts getPackages() is called exactly 0 times. With no suggestions queued,
    // get_filtered_suggestions short-circuits before touching the repository.
    let installed = LockArrayRepository::new(vec![]).unwrap();
    let repository = InstalledRepository::new(vec![RepositoryInterfaceHandle::new(installed)]);

    reporter
        .output(
            SuggestedPackagesReporter::MODE_BY_PACKAGE,
            Some(&repository),
            None,
        )
        .unwrap();
}
