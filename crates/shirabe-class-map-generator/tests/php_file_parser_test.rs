//! Not in Composer's test suite: composer/class-map-generator tests these cases itself, with files
//! that are not part of its distribution.

use bstr::BStr;
use shirabe_class_map_generator::php_file_parser::PhpFileParser;
use shirabe_php_shim::path_to_bytes;

#[test]
fn raw_source_preserves_class_extraction() {
    shirabe_php_rpc::install(shirabe_php_rpc::WorkerHooks::STANDALONE);
    let dir = tempfile::tempdir().unwrap();

    for (name, source, expected) in [
        (
            "hash comments",
            "<?php namespace HashComments; # class Fake {}\nclass Real {}\n",
            vec!["HashComments\\Real"],
        ),
        (
            "hash comment ending at a close tag",
            "<?php namespace HashClose; # question? class Fake {} ?> class Outside {} <?php class Real {}\n",
            vec!["HashClose\\Real"],
        ),
        (
            "slash comment ending at a close tag",
            "<?php namespace SlashClose; // question? class Fake {} ?> class Outside {} <?php class Real {}\n",
            vec!["SlashClose\\Real"],
        ),
        (
            "attributes",
            "<?php namespace Attributes;\n#[Attr(\"class Fake {}\")]\nclass Real {}\n",
            vec!["Attributes\\Real"],
        ),
        // Invalid PHP, a comment cannot split a keyword
        (
            "comment-spliced keyword",
            "<?php namespace Spliced; cl/**/ass Real {}\n",
            vec![],
        ),
        (
            "docblock class names",
            "<?php /** class Fake {} */ namespace Docblock; class Real { const TEXT = \"class Fake {}\"; }\n",
            vec!["Docblock\\Real"],
        ),
        ("empty file", "", vec![]),
        (
            "hash inside a shell string",
            "<?php namespace ShellHash; $cmd = `echo # class Fake {}`; class Real {}\n",
            vec!["ShellHash\\Real"],
        ),
        (
            "close tag inside a shell string",
            "<?php namespace ShellClose; $cmd = `echo // ?> class Fake {}`; class Real {}\n",
            vec!["ShellClose\\Real"],
        ),
    ] {
        let path = dir.path().join("source.php");
        std::fs::write(&path, source).unwrap();

        assert_eq!(
            expected,
            PhpFileParser::find_classes(BStr::new(&path_to_bytes(&path))).unwrap(),
            "{name}"
        );
    }
}
