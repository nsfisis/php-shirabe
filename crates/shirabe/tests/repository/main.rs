#[path = "../common/bootstrap.rs"]
mod bootstrap;
#[path = "../common/config_stub.rs"]
mod config_stub;
#[path = "../common/http_downloader_mock.rs"]
mod http_downloader_mock;
#[path = "../common/io_mock.rs"]
#[allow(dead_code)] // io_mock exposes more helpers than this binary uses
mod io_mock;
#[path = "../common/io_stub.rs"]
mod io_stub;
#[path = "../common/isolated_cwd.rs"]
mod isolated_cwd;
#[path = "../common/php_worker.rs"]
mod php_worker;
#[path = "../common/process_executor_mock.rs"]
mod process_executor_mock;
#[path = "../common/test_case.rs"]
mod test_case;

mod array_repository_test;
mod artifact_repository_test;
mod composer_repository_test;
mod composite_repository_test;
mod filesystem_repository_test;
mod filter_repository_test;
mod installed_repository_test;
mod path_repository_test;
mod platform_repository_test;
mod repository_factory_test;
mod repository_manager_test;
mod repository_set_test;
mod repository_utils_test;
mod vcs;
mod vcs_repository_test;
