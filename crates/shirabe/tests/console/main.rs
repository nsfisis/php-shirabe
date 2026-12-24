#[path = "../common/bootstrap.rs"]
mod bootstrap;
#[path = "../common/php_worker.rs"]
mod php_worker;
#[path = "../common/test_case.rs"]
mod test_case;

mod application_test;
mod html_output_formatter_test;
mod osc7501_program_status_encoder_test;
mod osc9_progress_encoder_test;
mod osc_helper_test;
mod program_status_test;
mod terminal_status_policy_test;
