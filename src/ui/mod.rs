pub mod about;
pub mod app;
pub mod binary_view;
pub mod commands;
pub mod compare_profile;
pub mod diffs_view;
pub mod file_dialog;
pub mod folder_view;
pub mod fonts;
pub mod help;
pub mod icons;
pub mod image_view;
pub mod job_dialog;
pub mod large_view;
#[cfg(target_os = "macos")]
mod macos;
pub mod markdown_view;
mod maximized;
pub mod operation_history;
mod os_cursor;
pub mod outline_panel;
pub mod page_images;
pub mod palette;
pub(crate) mod remote_folder;
pub mod revisions_dialog;
pub mod screenshot_steps;
pub mod sync_dialog;
pub mod syntax;
pub mod system_fonts;
pub mod tabs;
pub mod text_view;
pub mod theme;
pub mod theme_contrast;
pub mod theme_editor;
pub mod theme_file;
pub mod theme_folder;
pub mod theme_import;
pub mod theme_labels;
pub mod web_view;
pub mod widgets;
pub mod window_title;
pub mod xml_tree_view;

pub mod analysis;

pub mod baseline_panel;

pub mod merge_verification;
pub mod policy_panel;
