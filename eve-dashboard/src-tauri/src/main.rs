// Eve Dashboard — exe portable Windows : pas de fenêtre console en release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    eve_dashboard_lib::run();
}
