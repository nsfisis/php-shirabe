//! ref: composer/tests/Composer/Test/Console/TerminalStatusPolicyTest.php sha1:afc69ab7bc609c62708c5daaae6b3d50cd90cb6a

use bstr::{BStr, BString};
use shirabe::console::TerminalStatusPolicy;

fn assert_selects(data_set: &BStr, environment: &[(&BStr, &BStr)], expected: &[&BStr]) {
    let policy = TerminalStatusPolicy::new(
        &environment
            .iter()
            .map(|(name, value)| (BString::from(*name), BString::from(*value)))
            .collect(),
    );
    let commands: Vec<&BStr> = policy
        .get_encoders()
        .iter()
        .map(|encoder| encoder.get_command())
        .collect();
    assert_eq!(expected, commands, "{data_set:?}");
}

#[test]
fn test_selects_protocols() {
    for (data_set, environment, expected) in provide_environments() {
        assert_selects(data_set, &environment, &expected);
    }
}

fn provide_environments() -> Vec<(
    &'static BStr,
    Vec<(&'static BStr, &'static BStr)>,
    Vec<&'static BStr>,
)> {
    vec![
        (BStr::new("unknown"), vec![], vec![BStr::new("7501")]),
        (
            BStr::new("auto"),
            vec![(BStr::new("COMPOSER_TERMINAL_STATUS"), BStr::new("auto"))],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("empty default"),
            vec![(BStr::new("COMPOSER_TERMINAL_STATUS"), BStr::new(""))],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("ANSI support alone"),
            vec![(BStr::new("TERM"), BStr::new("xterm-256color"))],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("Windows Terminal"),
            vec![(BStr::new("WT_SESSION"), BStr::new("session-id"))],
            vec![BStr::new("9;4"), BStr::new("7501")],
        ),
        (
            BStr::new("ConEmu"),
            vec![(BStr::new("ConEmuANSI"), BStr::new("ON"))],
            vec![BStr::new("9;4"), BStr::new("7501")],
        ),
        (
            BStr::new("ConEmu disabled"),
            vec![(BStr::new("ConEmuANSI"), BStr::new("OFF"))],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("Ghostty"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.2.0")),
            ],
            vec![BStr::new("9;4"), BStr::new("7501")],
        ),
        (
            BStr::new("newer Ghostty"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.3.0")),
            ],
            vec![BStr::new("9;4"), BStr::new("7501")],
        ),
        (
            BStr::new("older Ghostty"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.1.3")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("missing version"),
            vec![(BStr::new("TERM_PROGRAM"), BStr::new("ghostty"))],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("unrecognized version"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("unknown")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("iTerm2"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("iTerm.app")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("3.6.6")),
            ],
            vec![BStr::new("9;4"), BStr::new("7501")],
        ),
        (
            BStr::new("older iTerm2"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("iTerm.app")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("3.6.5")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("unknown program"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("Other")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("99.0.0")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("tmux"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.2.0")),
                (BStr::new("TMUX"), BStr::new("/socket")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("screen"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.2.0")),
                (BStr::new("STY"), BStr::new("session")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("screen TERM"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.2.0")),
                (BStr::new("TERM"), BStr::new("screen-256color")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("tmux TERM"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.2.0")),
                (BStr::new("TERM"), BStr::new("tmux-256color")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("SSH connection"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.2.0")),
                (BStr::new("SSH_CONNECTION"), BStr::new("connection")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("SSH terminal"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.2.0")),
                (BStr::new("SSH_TTY"), BStr::new("/dev/pts/1")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("off"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.2.0")),
                (BStr::new("COMPOSER_TERMINAL_STATUS"), BStr::new("off")),
            ],
            vec![],
        ),
        (
            BStr::new("7501 only"),
            vec![
                (BStr::new("TERM_PROGRAM"), BStr::new("ghostty")),
                (BStr::new("TERM_PROGRAM_VERSION"), BStr::new("1.2.0")),
                (BStr::new("COMPOSER_TERMINAL_STATUS"), BStr::new("7501")),
            ],
            vec![BStr::new("7501")],
        ),
        (
            BStr::new("progress only"),
            vec![(BStr::new("COMPOSER_TERMINAL_STATUS"), BStr::new("9;4"))],
            vec![BStr::new("9;4")],
        ),
        (
            BStr::new("both explicit"),
            vec![(BStr::new("COMPOSER_TERMINAL_STATUS"), BStr::new("7501,9;4"))],
            vec![BStr::new("9;4"), BStr::new("7501")],
        ),
        (
            BStr::new("explicit through tmux"),
            vec![
                (BStr::new("COMPOSER_TERMINAL_STATUS"), BStr::new("7501,9;4")),
                (BStr::new("TMUX"), BStr::new("/socket")),
            ],
            vec![BStr::new("9;4"), BStr::new("7501")],
        ),
        (
            BStr::new("duplicates"),
            vec![(
                BStr::new("COMPOSER_TERMINAL_STATUS"),
                BStr::new("9;4,7501,9;4"),
            )],
            vec![BStr::new("9;4"), BStr::new("7501")],
        ),
        (
            BStr::new("whitespace"),
            vec![(
                BStr::new("COMPOSER_TERMINAL_STATUS"),
                BStr::new(" 7501, 9;4 "),
            )],
            vec![BStr::new("9;4"), BStr::new("7501")],
        ),
    ]
}

#[test]
fn test_ignores_invalid_setting() {
    for (setting, expected) in provide_invalid_settings() {
        assert_selects(
            setting,
            &[(BStr::new("COMPOSER_TERMINAL_STATUS"), setting)],
            &expected,
        );
    }
}

fn provide_invalid_settings() -> Vec<(&'static BStr, Vec<&'static BStr>)> {
    vec![
        (BStr::new("unknown"), vec![]),
        (BStr::new("0"), vec![]),
        (BStr::new("false"), vec![]),
        (BStr::new("auto,7501"), vec![BStr::new("7501")]),
        (BStr::new("off,9;4"), vec![BStr::new("9;4")]),
        (BStr::new("7501,"), vec![BStr::new("7501")]),
        (BStr::new("7501,unknown"), vec![BStr::new("7501")]),
    ]
}
