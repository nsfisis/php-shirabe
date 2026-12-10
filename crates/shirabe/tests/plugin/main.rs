#[path = "../common/async_runtime.rs"]
mod async_runtime;
#[path = "../common/bootstrap.rs"]
mod bootstrap;
#[path = "../common/config_stub.rs"]
mod config_stub;
#[path = "../common/php_worker.rs"]
mod php_worker;
#[path = "../common/test_case.rs"]
mod test_case;

mod alias_package_test;
mod anonymous_class_message_test;
mod e2e_async_test;
mod e2e_autoload_generator_test;
mod e2e_buffer_io_test;
#[cfg(unix)]
mod e2e_bytes_command_test;
mod e2e_command_event_test;
mod e2e_command_provider_test;
mod e2e_exception_test;
mod e2e_extension_installer_test;
mod e2e_file_download_test;
mod e2e_global_plugin_script_test;
mod e2e_http_discovery_test;
mod e2e_http_downloader_test;
mod e2e_installed_versions_test;
mod e2e_installer_event_test;
mod e2e_installer_test;
mod e2e_installers_test;
mod e2e_jetpack_autoloader_test;
mod e2e_kept_event_test;
mod e2e_locker_test;
mod e2e_normalize_test;
mod e2e_package_event_test;
mod e2e_phpcs_installer_test;
mod e2e_plugin_loaders_test;
mod e2e_pre_pool_create_test;
mod e2e_process_executor_test;
mod e2e_script_command_test;
mod e2e_script_event_test;
mod e2e_script_find_test;
mod e2e_symfony_runtime_test;
mod e2e_worker_exit_test;
mod platform_env_test;
mod plugin_installer_test;
mod subscriber_test;
mod value_round_trip_test;
