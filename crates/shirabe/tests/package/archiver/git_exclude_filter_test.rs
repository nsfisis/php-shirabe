//! ref: composer/tests/Composer/Test/Package/Archiver/GitExcludeFilterTest.php sha1:c446b996177ee0ad1c8f4f567c3faa783ec077a2

use crate::test_case::get_unique_tmp_directory;
use bstr::BStr;
use shirabe::package::archiver::{BaseExcludeFilter as _, GitExcludeFilter};

#[test]
fn test_pattern_escape() {
    for (ignore, expected) in provide_patterns() {
        let filter = GitExcludeFilter::new("/").unwrap();

        assert_eq!(expected, filter.parse_git_attributes_line(ignore));
    }
}

fn provide_patterns() -> Vec<(&'static BStr, Option<(bstr::BString, bool, bool)>)> {
    vec![
        (
            BStr::new("app/config/parameters.yml export-ignore"),
            Some((
                bstr::BString::from(r"{app/config/parameters\.yml(?:$|/)}"),
                false,
                false,
            )),
        ),
        (
            BStr::new("app/config/parameters.yml -export-ignore"),
            Some((
                bstr::BString::from(r"{app/config/parameters\.yml(?:$|/)}"),
                true,
                false,
            )),
        ),
        (BStr::new("!x export-ignore text"), None),
        (BStr::new("!x export-ignore"), None),
        (BStr::new("[attr]m export-ignore text"), None),
        (
            BStr::new("[attr] export-ignore"),
            Some((
                bstr::BString::from(r"{/[[attr]&&[^.]](?:$|/)}"),
                false,
                false,
            )),
        ),
    ]
}

#[test]
fn test_export_ignore_rules() {
    for (data_set, attributes, expected) in provide_export_ignore_rules() {
        let source = get_unique_tmp_directory();
        std::fs::write(source.path().join(".gitattributes"), attributes).unwrap();
        let filter = GitExcludeFilter::new(source.path()).unwrap();

        for (path, exclude) in expected {
            assert_eq!(
                exclude,
                filter.filter(path, false),
                "{data_set:?}: {path:?}"
            );
        }
    }
}

fn provide_export_ignore_rules() -> Vec<(&'static BStr, &'static BStr, Vec<(&'static BStr, bool)>)>
{
    vec![
        (
            BStr::new("set alongside another attribute"),
            BStr::new(
                "phpstan-baseline.neon export-ignore linguist-generated=true\nfile text export-ignore\n",
            ),
            vec![
                (BStr::new("/phpstan-baseline.neon"), true),
                (BStr::new("/file"), true),
            ],
        ),
        (
            BStr::new("later attributes override earlier attributes"),
            BStr::new(
                "file export-ignore -export-ignore text\nfile2 -export-ignore export-ignore text\nreset export-ignore !export-ignore\nvalue export-ignore export-ignore=false\n",
            ),
            vec![
                (BStr::new("/file"), false),
                (BStr::new("/file2"), true),
                (BStr::new("/reset"), false),
                (BStr::new("/value"), false),
            ],
        ),
        (
            BStr::new("later matching lines override each export-ignore state"),
            BStr::new(
                "*.txt export-ignore\nunset.txt -export-ignore text\nreset.txt !export-ignore text\nvalue.txt export-ignore=false text\npreserve.txt text linguist-generated=true\n",
            ),
            vec![
                (BStr::new("/unset.txt"), false),
                (BStr::new("/reset.txt"), false),
                (BStr::new("/value.txt"), false),
                (BStr::new("/preserve.txt"), true),
            ],
        ),
        (
            BStr::new("reset as the only attribute"),
            BStr::new("*.txt export-ignore\nkeep.txt !export-ignore\n"),
            vec![
                (BStr::new("/keep.txt"), false),
                (BStr::new("/other.txt"), true),
            ],
        ),
        (
            BStr::new("value as the only attribute"),
            BStr::new("*.txt export-ignore\nkeep.txt export-ignore=x\n"),
            vec![
                (BStr::new("/keep.txt"), false),
                (BStr::new("/other.txt"), true),
            ],
        ),
        (
            BStr::new("quoted paths use Git escapes"),
            BStr::new(
                "\"quoted file\" text export-ignore\n\"escaped\\040file\" export-ignore text",
            ),
            vec![
                (BStr::new("/quoted file"), true),
                (BStr::new("/quoted"), false),
                (BStr::new("/escaped file"), true),
            ],
        ),
        (
            BStr::new("quoted word with a single attribute"),
            BStr::new("\"plain\" export-ignore"),
            vec![
                (BStr::new("/plain"), true),
                (BStr::new("/\"plain\""), false),
            ],
        ),
        (
            BStr::new("escaped space with a single attribute"),
            BStr::new("\"escaped\\040file\" export-ignore"),
            vec![(BStr::new("/escaped file"), true)],
        ),
        (
            BStr::new("quoted path without a space before the attributes"),
            BStr::new("\"plain\"export-ignore"),
            vec![(BStr::new("/plain"), true)],
        ),
        (
            BStr::new("nothing below an excluded directory is re-included"),
            BStr::new(
                "docs export-ignore\ndocs/sub -export-ignore\ndocs/sub/keep.md !export-ignore\n*.md export-ignore\nREADME.md -export-ignore\n",
            ),
            vec![
                (BStr::new("/docs/sub/keep.md"), true),
                (BStr::new("/docs/sub"), true),
                (BStr::new("/src/README.md"), false),
                (BStr::new("/src/other.md"), true),
            ],
        ),
        (
            BStr::new("macros expand in place"),
            BStr::new(
                "a dist-ignore\n[attr]dist-ignore export-ignore\n[attr]nested text dist-ignore\n[attr]keep -export-ignore\n[attr]loop loop export-ignore\nb nested\nc export-ignore keep\nd keep dist-ignore\ne export-ignore -dist-ignore\nf !nested\ng loop\n",
            ),
            vec![
                (BStr::new("/a"), true),
                (BStr::new("/b"), true),
                (BStr::new("/c"), false),
                (BStr::new("/d"), true),
                (BStr::new("/e"), true),
                (BStr::new("/f"), false),
                (BStr::new("/g"), true),
            ],
        ),
    ]
}
