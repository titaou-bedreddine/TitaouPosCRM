pub mod auth;
pub mod cloudsync;
pub mod commands;
pub mod database;
pub mod models;
pub mod network;
pub mod printing;
pub mod server;
pub mod services;

use database::DbState;
use tauri::Manager;

/// Wrap the generated Tauri command handler with LAN client forwarding:
/// whitelisted business commands are executed on the shop server while this
/// PC is a connected client; everything else runs locally. The wrapper is a
/// named function so the `generate_handler!` closure gets its expected type.
fn lan_wrap_invoke_handler(
    generated: impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
        let cmd = invoke.message.command().to_string();
        if network::should_forward_ipc(&cmd) {
            let payload = match invoke.message.payload() {
                tauri::ipc::InvokeBody::Json(v) => {
                    serde_json::to_string(v).unwrap_or_else(|_| "null".to_string())
                }
                tauri::ipc::InvokeBody::Raw(_) => "null".to_string(),
            };
            let resolver = invoke.resolver;
            resolver.respond_async(async move {
                match network::forward_ipc(cmd, payload).await {
                    Ok(v) => Ok(tauri::ipc::InvokeResponseBody::Json(v.to_string())),
                    Err(e) => Err(tauri::ipc::InvokeError::from(e)),
                }
            });
            return true;
        }
        // Local execution on this PC: when it is the serving authority AND
        // the command is a known mutation, broadcast its event so THIS UI
        // and every connected terminal invalidate in real time.
        network::note_local_mutation(&cmd);
        generated(invoke)
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {    let db_state = DbState::new().expect("Failed to initialize database");

    // Startup backup — OFF the critical path (owner: the login page must
    // never wait on a full-database backup; the once-per-day rule stays).
    std::thread::Builder::new()
        .name("startup-backup".into())
        .spawn(|| {
            let Ok(db) = DbState::new() else { return };
            crate::services::settings_service::run_startup_backup(&db);
        })
        .ok();

    server::set_diag_db(DbState::new().expect("diag db"));
    // The LAN shop API shares the same authoritative SQLite file (its own
    // WAL connection) — set BEFORE the server starts serving /api/v1.
    network::server_api::set_api_db(DbState::new().expect("lan api db"));
    server::start_local_api_server();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // A second launch just focuses the existing window.
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .manage(db_state)
        .setup(|app| {
            // LAN shop networking: discovery, election, client/server roles.
            network::init(app.handle().clone(), DbState::new().expect("network db"));
            // Cloud sync loop (TitaouCRM): only ever acts on the coordinator
            // (server/standalone); client terminals see coordinator=false.
            cloudsync::spawn_loop(std::sync::Arc::new(DbState::new().expect("cloud db")));
            Ok(())
        })
        .invoke_handler(lan_wrap_invoke_handler(tauri::generate_handler![
            commands::login,
            commands::network_begin_search,
            commands::get_active_users,
            commands::change_user_password,
            commands::get_user_by_qr,
            commands::get_dashboard_stats,
            commands::get_family_sales,
            commands::get_family_stock,
            commands::get_analytics_report,
            commands::session_report_data,
            commands::get_active_cash_session,
            commands::open_cash_session,
            commands::add_cash_movement,
            commands::close_cash_session,
            commands::list_cash_movements,
            commands::list_session_history,
            commands::edit_opening_balance,
            commands::edit_cash_session,
            commands::archive_cash_session,
            commands::delete_cash_session,
            commands::search_products,
            commands::save_product,
            commands::delete_product,
            commands::get_categories,
            commands::save_category,
            commands::delete_category,
            commands::get_units,
            commands::toggle_product_pin,
            commands::list_packagings,
            commands::list_all_packagings,
            commands::save_packagings,
            commands::reorder_pinned_products,
            commands::process_sale,
            commands::create_sale,
            commands::replace_sale,
            commands::list_sales,
            commands::get_sale_items,
            commands::get_last_sale,
            commands::get_sale_by_number,
            commands::hold_sale,
            commands::list_held_sales,
            commands::delete_held_sale,
            commands::list_customers,
            commands::get_customer_stats,
            commands::save_customer,
            commands::delete_customer,
            commands::toggle_customer_pin,
            commands::record_customer_debt_payment,
            commands::clear_customer_debt,
            commands::clear_supplier_debt,
            commands::list_debt_clear_log,
            commands::list_suppliers,
            commands::get_supplier_stats,
            commands::save_supplier,
            commands::delete_supplier,
            commands::toggle_supplier_pin,
            commands::record_supplier_debt_payment,
            commands::list_supplier_debt_payments,
            commands::create_purchase,
            commands::update_purchase,
            commands::get_purchase_items,
            commands::delete_purchase,
            commands::list_purchases,
            commands::add_expense,
            commands::update_expense,
            commands::list_expenses,
            commands::delete_expense,
            commands::get_unloading_expense_category_id,
            commands::list_employees,
            commands::save_employee,
            commands::find_employee_by_rfid,
            commands::login_with_rfid,
            commands::resolve_scale_scan,
            commands::print_escpos_raw,
            commands::next_employee_code,
            commands::delete_employee,
            commands::list_payrolls,
            commands::record_employee_advance,
            commands::record_employee_extra_day,
            commands::list_employee_extra_days,
            commands::delete_employee_extra_day,
            commands::record_employee_absence,
            commands::list_employee_absences,
            commands::toggle_user_pin,
            commands::list_employee_advances,
            commands::get_all_settings,
            commands::set_setting,
            commands::set_multiple_settings,
            commands::send_telegram_message,
            commands::send_telegram_recap,
            commands::print_html_direct,
            commands::print_label_job,
            commands::print_a4_document,
            commands::test_a4_printer,
            commands::get_system_printers,
            commands::get_setting,
            commands::get_price_history,
            commands::get_quantity_history,
            commands::clear_transaction_history,
            commands::get_hwid,
            commands::verify_license,
            commands::activate_online,
            commands::factory_reset,
            commands::test_scale_connection,
            commands::upload_product_to_scale,
            commands::upload_all_scalable_to_scale,
            commands::fetch_products_from_scale,
            commands::get_scale_sync_logs,
            commands::open_serial_cash_drawer,
            commands::delete_sale,
            commands::verify_admin_password,
            commands::save_unit,
            commands::backup_database,
            commands::restore_database,
            commands::restore_settings_only,
            commands::create_backup,
            commands::run_scheduled_backup,
            commands::list_backups,
            commands::validate_backup_file,
            commands::pick_backup_folder,
            commands::pick_backup_file,
            commands::get_app_version,
            commands::get_all_users,
            commands::get_all_roles,
            commands::create_user,
            commands::update_user,
            commands::delete_user,
            commands::check_github_update,
            commands::download_and_install_update,
            commands::set_autostart,
            commands::get_autostart,
            commands::list_printers,
            commands::run_payroll_reminder_scan,
            commands::list_app_notifications,
            commands::dismiss_app_notification,
            commands::get_server_status,
            // LAN shop network
            commands::network_cmds::network_get_status,
            commands::network_cmds::network_get_log,
            commands::network_cmds::network_discovered_servers,
            commands::network_cmds::network_set_setup,
            commands::network_cmds::network_set_role,
            commands::network_cmds::network_set_pc_name,
            commands::network_cmds::network_set_flags,
            commands::network_cmds::network_become_server,
            commands::network_cmds::network_probe_server,
            commands::network_cmds::network_join_server,
            commands::network_cmds::network_leave_shop,
            commands::network_cmds::network_block_device,
            commands::network_cmds::network_remove_device,
            commands::network_cmds::network_rename_device,
            commands::network_cmds::network_logout,
            commands::network_cmds::network_open_firewall,
            commands::network_cmds::network_forward,
            // Cloud sync (TitaouCRM) — local-only, never LAN-forwarded
            cloudsync::cloud_cmds::cloud_configure,
            cloudsync::cloud_cmds::cloud_get_status,
            cloudsync::cloud_cmds::cloud_sync_now,
            cloudsync::cloud_cmds::cloud_disconnect,
            cloudsync::cloud_cmds::cloud_test_connection,
            cloudsync::cloud_cmds::cloud_setup_code,
            cloudsync::cloud_cmds::cloud_push_catalog,
            cloudsync::cloud_cmds::cloud_reconcile_stock,
            cloudsync::cloud_cmds::cloud_promotions_list,
            cloudsync::cloud_cmds::cloud_promotion_save,
            cloudsync::cloud_cmds::cloud_promotion_delete,
            cloudsync::cloud_cmds::cloud_promotions_reset,
            cloudsync::cloud_cmds::cloud_promotions_active,
            cloudsync::cloud_cmds::cloud_products_for_promos,
            cloudsync::cloud_cmds::cloud_routable_orders,
            cloudsync::cloud_cmds::cloud_create_route,
            cloudsync::cloud_cmds::cloud_delete_route,
            cloudsync::cloud_cmds::cloud_field_order_detail,
            cloudsync::cloud_cmds::cloud_field_order_edit,
            cloudsync::cloud_cmds::cloud_field_order_delete,
            cloudsync::cloud_cmds::cloud_route_detail,
            cloudsync::cloud_cmds::cloud_update_route,
            cloudsync::cloud_cmds::cloud_set_client_visit_days,
            cloudsync::cloud_cmds::cloud_get_saved_config,
            cloudsync::cloud_cmds::cloud_field_orders,
            cloudsync::cloud_cmds::cloud_field_order_lines,
            cloudsync::cloud_cmds::cloud_team_members,
            cloudsync::cloud_cmds::cloud_team_invite,
            cloudsync::cloud_cmds::cloud_team_update,
            cloudsync::cloud_cmds::cloud_team_delete,
            cloudsync::cloud_cmds::cloud_field_staff,
            cloudsync::cloud_cmds::cloud_deletion_requests,
            cloudsync::cloud_cmds::cloud_approve_deletion,
            cloudsync::cloud_cmds::cloud_reject_deletion,
            cloudsync::cloud_cmds::cloud_recent_routes,
            cloudsync::cloud_cmds::cloud_route_order_items,
            cloudsync::cloud_cmds::cloud_create_truck_load,
            cloudsync::cloud_cmds::cloud_record_truck_return,
            cloudsync::cloud_cmds::cloud_update_truck_load,
            cloudsync::cloud_cmds::cloud_delete_truck_load,
            cloudsync::cloud_cmds::cloud_purge_truck,
            cloudsync::cloud_cmds::cloud_purge_truck_load,
            cloudsync::cloud_cmds::cloud_purge_truck_history,
            cloudsync::cloud_cmds::cloud_truck_loads,
            // Direct Sale back-office (trucks + trips) — local-only like all cloud commands
            cloudsync::cloud_cmds::cloud_list_trucks,
            // Maps page: client GPS + truck live positions (local-only).
            cloudsync::cloud_cmds::cloud_clients_positions,
            cloudsync::cloud_cmds::cloud_truck_positions,
            // Client profile popup: surface FIELD-app sales (CRM orders).
            cloudsync::cloud_cmds::cloud_client_id_for_customer,
            cloudsync::cloud_cmds::cloud_client_orders,
            // Messaging: field app <-> each other <-> the POS desk.
            cloudsync::cloud_cmds::cloud_chat_list,
            cloudsync::cloud_cmds::cloud_chat_send,
            cloudsync::cloud_cmds::cloud_chat_mark_read,
            cloudsync::cloud_cmds::cloud_save_truck,
            cloudsync::cloud_cmds::cloud_start_truck_trip,
            cloudsync::cloud_cmds::cloud_open_truck_reconciliation,
            cloudsync::cloud_cmds::cloud_close_truck_trip,
            cloudsync::cloud_cmds::cloud_reopen_truck_trip,
            cloudsync::cloud_cmds::cloud_return_truck_stock,
            cloudsync::cloud_cmds::cloud_product_on_trucks,
            cloudsync::cloud_cmds::cloud_truck_stock,
            cloudsync::cloud_cmds::cloud_add_truck_trip_expense,
            cloudsync::cloud_cmds::cloud_stats_truck_trips,
            cloudsync::cloud_cmds::cloud_get_org_flags,
            cloudsync::cloud_cmds::cloud_set_org_flags,
            cloudsync::cloud_cmds::cloud_list_clients,
            cloudsync::cloud_cmds::cloud_get_itinerary,
            cloudsync::cloud_cmds::cloud_save_itinerary,
            cloudsync::cloud_cmds::cloud_delete_itinerary,
            cloudsync::cloud_cmds::cloud_today_itineraries,
            cloudsync::cloud_cmds::cloud_trip_orders,
            cloudsync::cloud_cmds::cloud_recent_direct_orders,
            cloudsync::cloud_cmds::cloud_warehouse_stock,
            cloudsync::cloud_cmds::cloud_direct_order_detail,
            cloudsync::cloud_cmds::cloud_cancel_direct_order,
            cloudsync::cloud_cmds::cloud_update_direct_order,
            cloudsync::cloud_cmds::cloud_trip_settlement,
            commands::deposit_truck_settlement,
            commands::list_deposited_truck_settlements,
            commands::product_cloud_map,
            commands::return_truck_settlement,
            commands::get_packaging_types,
            commands::save_packaging_type,
            commands::delete_packaging_type,
            cloudsync::cloud_cmds::get_sale_loading_fee,
            cloudsync::cloud_cmds::cloud_get_sales_mode,
            cloudsync::cloud_cmds::cloud_org_name,
            cloudsync::cloud_cmds::cloud_set_org_name,
            cloudsync::cloud_cmds::cloud_set_sales_mode,
            cloudsync::cloud_cmds::cloud_delete_truck,
            cloudsync::cloud_purge::cloud_purge_entities,
            cloudsync::cloud_purge::cloud_browse_table,
            cloudsync::cloud_purge::cloud_deactivate_row,
            cloudsync::cloud_purge::cloud_delete_row,
            cloudsync::cloud_cmds::get_loading_fees_summary,
        ]))
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}