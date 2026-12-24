//! ref: composer/tests/Composer/Test/Util/LoopTest.php sha1:99edb5497aec23a2e25687ed668cc26542c638fc

use bstr::ByteSlice as _;
use shirabe::config::Config;
use shirabe::console::ProgramStatus;
use shirabe::io::{ConsoleIO, NullIO};
use shirabe::util::r#loop::Loop;
use shirabe::util::sync_executor::block_on;
use shirabe::util::{HttpDownloader, Platform};
use shirabe_php_shim::bformat;
use shirabe_symfony_console::helper::{HelperSet, ProgressBar};
use shirabe_symfony_console::input::ArrayInput;
use shirabe_symfony_console::output::{BufferedOutput, output_interface};

/// A Loop on a mocked HttpDownloader that answers `countActiveJobs()` with each of `counts`.
fn make_loop(counts: impl IntoIterator<Item = i64>) -> Loop {
    let downloader = HttpDownloader::__new_mock(
        std::rc::Rc::new(NullIO::new()),
        std::rc::Rc::new(Config::new(false, None)),
    );
    let mut r#loop = Loop::new(std::rc::Rc::new(downloader), None);
    r#loop.__mock_active_jobs(counts);
    r#loop
}

fn make_progress_bar() -> ProgressBar {
    ProgressBar::new(
        std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
            None, false, None,
        ))),
        0,
        1.0 / 25.0,
    )
}

#[test]
#[serial_test::serial]
fn test_progress_reporting_does_not_abort_after_plugin_changes_status() {
    let original_setting = Platform::get_env("COMPOSER_TERMINAL_STATUS");
    Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501,9;4").unwrap();
    for status in [
        ProgramStatus::idle(None),
        ProgramStatus::done(None),
        ProgramStatus::error(None),
        ProgramStatus::clear(None),
    ] {
        let output = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
            Some(output_interface::VERBOSITY_NORMAL),
            true,
            None,
        )));
        let io = ConsoleIO::new(
            std::rc::Rc::new(std::cell::RefCell::new(
                ArrayInput::new(vec![], None).unwrap(),
            )),
            output.clone(),
            HelperSet::new(vec![]),
        );
        io.write_program_status(status.clone());
        output.borrow().fetch();

        let r#loop = make_loop([2, 1, 0]);
        let mut progress = make_progress_bar();
        block_on(r#loop.wait_with_on_progress(
            vec![],
            Some(&mut progress),
            Some(&|percent| io.write_progress(Some(percent))),
        ))
        .unwrap();
        io.write_progress(None);

        assert_eq!(2, progress.get_progress());
        let written = output.borrow().fetch();
        assert!(!written.contains_str(":progress="), "{written:?}");
        assert!(
            written.ends_with(&bformat!(
                "\x1b]7501;state={}:app=composer\x1b\\",
                status.get_state()
            )),
            "{written:?}"
        );
    }
    match original_setting {
        None => Platform::clear_env("COMPOSER_TERMINAL_STATUS").unwrap(),
        Some(setting) => Platform::put_env("COMPOSER_TERMINAL_STATUS", setting).unwrap(),
    }
}

#[test]
fn test_reports_progress_and_final_completion() {
    let r#loop = make_loop([3, 2, 0]);
    let percentages = std::cell::RefCell::new(vec![]);
    block_on(r#loop.wait_with_on_progress(
        vec![],
        Some(&mut make_progress_bar()),
        Some(&|percent| percentages.borrow_mut().push(percent)),
    ))
    .unwrap();
    let percentages = percentages.into_inner();
    assert_eq!(33, percentages[0]);
    assert_eq!(100, percentages[percentages.len() - 1]);
}

#[test]
fn test_does_not_report_progress_without_progress_bar() {
    let r#loop = make_loop([0]);
    block_on(r#loop.wait_with_on_progress(vec![], None, Some(&|_| panic!("Progress is disabled"))))
        .unwrap();
}
