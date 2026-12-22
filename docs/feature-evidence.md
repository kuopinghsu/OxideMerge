# Feature evidence register

What each capability that the user guide, the README or the feature comparison claims rests on: whether it is in the last release, the code
that implements it, the automated tests that check it, and the document section that owns its
description. It is for maintainers and reviewers, in English only. See
[Which document says what](development.md#which-document-says-what) for the documents
themselves. The README is an overview and names only the main capabilities; the guide describes them
all.

**Reviewed:** December 21, 2026, against `main` at `402234a8bd73f78e944838528b1570062efd3588` and
the uncommitted changes of that day. **Version:** 0.9.13, not released. **Last release:** 0.9.12,
tag `v0.9.12` (`d6a8af0cb1b9d6ea0a231a86469bd26242f3b072`).

`make docs-check` checks this file: every row has a status below, every source file and test it
names exists, a row without a test is marked *unverified*, every link leads to a section that
exists, and [every row of the feature comparison](#feature-comparison-rows) has its evidence here. It does not check that a test still tests what the row says, or that a status is still
true: review a row when its capability changes, and the statuses at each release.

## Status

| Status | Meaning |
|---|---|
| `released` | In the 0.9.12 download: checked at tag `v0.9.12`, by its interface strings, command-line options or code. |
| `0.9.13` | Only on `main`. The README marks it *(0.9.13)*, and the user guides say that 0.9.13 is not released yet. |
| `changed in 0.9.13` | Released, but the documents describe behavior added after 0.9.12. |
| `partial` | Works with limits that the user guide states, or that the row's notes give. |
| `unverified` | No automated test checks it; it was checked by hand, or not at all. |

*Since* is the first version whose changelog entry adds the capability. Five entries were added
to released sections after the release, for capabilities the notes had left out (I03, I04, I31). Later
additions are in *Limits*. A capability that is only planned (the implementation roadmap)
has no row: no document may describe it as available.

## Files and folders

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F001 | Two- and three-way file and folder comparison | released | 0.9.0 | `src/core/folder.rs`, `src/core/diff.rs` | `tests/cli.rs::three_way_compares_list_their_blocks`, `tests/cli.rs::folder_compares_list_and_report_the_differences`, `src/ui/guide_workflow_tests.rs::the_sample_folders_differ_in_as_many_files_as_the_guide_says` | [three-way-merge](user-guide.adoc#three-way-merge), [folder-comparison](user-guide.adoc#folder-comparison) |  |
| F002 | Subfolders, name filters and copying items between folders | released | 0.9.0 | `src/core/folder.rs`, `src/core/filter.rs` | `src/core/folder.rs::a_folder_copied_through_a_filter_leaves_out_what_it_does`, `src/core/filter.rs::mask_filter` | [folder-comparison](user-guide.adoc#folder-comparison), [filters](user-guide.adoc#filters) |  |
| F003 | Pairing a left-only file with a right-only one | released | 0.9.11 | `src/ui/folder_view.rs`, `src/core/project.rs` | `src/ui/folder_view.rs::paired_files_resolve_independently_and_a_missing_file_disables_the_pair`, `src/core/project.rs::saves_loads_and_reads_winmerge_projects` | [folder-comparison](user-guide.adoc#folder-comparison) |  |
| F004 | *Changes* column: how much of each file changed | 0.9.13 | 0.9.13 | `src/core/folder_statistics.rs`, `src/ui/folder_view.rs` | `src/core/folder_statistics.rs::every_value_records_the_method_options_and_sides_it_was_measured_under`, `src/core/folder_statistics.rs::moved_lines_reach_the_listing_the_calculation_and_the_xml_report` | [folder-comparison](user-guide.adoc#folder-comparison) |  |
| F005 | *All differences* of a folder comparison in one tab | released | 0.9.3 | `src/ui/diffs_view.rs` | `src/ui/diffs_view.rs::kind_filter_and_change_entries_match_folder_status`, `src/ui/diffs_view.rs::copies_a_difference_undoes_it_and_saves_a_new_file` | [all-differences](user-guide.adoc#all-differences) |  |
| F006 | Docked preview that steps on to the next file and the next conflict | released | 0.9.8 | `src/ui/folder_view.rs` | `src/ui/gui_tests.rs::the_docked_file_compare_steps_through_differences_and_on_to_other_files`, `src/ui/folder_view.rs::next_conflict_goes_through_open_conflicts_of_the_files_both_sides_changed` | [folder-navigation](user-guide.adoc#folder-navigation) | Binary and image previews since 0.9.12, read-only. |
| F007 | Mirror and update synchronization, undone on failure or *Stop* | released | 0.9.8 | `src/core/folder_sync.rs`, `src/ui/sync_dialog.rs` | `src/core/folder_sync.rs::stopping_undoes_what_was_done`, `src/core/folder_sync.rs::a_file_renamed_in_the_source_shows_as_a_rename_and_is_moved`, `src/core/folder_sync.rs::a_source_file_changed_after_the_preview_is_refused`, `tests/cli.rs::folders_are_synchronized_from_a_plan_checked_again_before_applying` | [folder-sync](user-guide.adoc#folder-sync), [operation-history](user-guide.adoc#operation-history) | Files change one at a time; a rename across drives is a copy and a deletion; no watching for changes. |
| F008 | Two-way synchronization against a common ancestor folder | released | 0.9.11 | `src/core/folder_sync.rs`, `src/ui/sync_dialog.rs` | `src/core/folder_sync.rs::two_way_sync_reconciles_both_sides_and_recovers_one_transaction` | [folder-sync](user-guide.adoc#folder-sync) | Two local folders only. |
| F009 | Archives as folders, with passwords, written back when saved | released | 0.9.0 | `src/core/archive.rs`, `src/core/archive/rar.rs` | `src/core/archive.rs::password_protected_zips_open_with_their_password_and_stay_encrypted`, `src/core/archive.rs::rar_archives_are_not_written_back`, `src/ui/format_tests.rs::three_archives_merge_into_the_middle_one`, `src/ui/gui_tests.rs::save_writes_the_archives_of_the_tab_that_compares_them` | [archives](user-guide.adoc#archives), [archives-saving](user-guide.adoc#archives-saving), [archives-read-only](user-guide.adoc#archives-read-only) | RAR, signed packages and archives recognized only by content are read-only; split archives are not read. Up to 0.9.12 *Save* was off in the comparison's own tab, and only *Save all* wrote it. RAR since 0.9.9. |
| F010 | Compare with a Git, Subversion or Mercurial revision (`--rev`) | released | 0.9.3 | `src/core/vcs.rs`, `src/core/git.rs` | `tests/cli.rs::format_regression_git_revision_checkout_modes`, `tests/cli.rs::subversion_working_copies_compare_with_their_revisions` | [git-revision](user-guide.adoc#git-revision) | Not Perforce. Subversion and Mercurial since 0.9.8. |
| F011 | Compare two revisions (`--rev-left`, `--rev-right`, `--commit`, `--revision-scope`) | 0.9.13, partial | 0.9.13 | `src/core/revisions.rs`, `src/ui/revisions_dialog.rs` | `tests/cli.rs::two_revisions_compare_without_the_working_copy`, `src/core/revisions.rs::the_merge_base_of_two_branches_is_the_left_side`, `tests/cli.rs::two_revision_changed_scope_compares_retargeted_symlinks`, `src/ui/guide_workflow_tests.rs::two_tags_are_compared_with_only_the_files_that_differ` | [two-revisions](user-guide.adoc#two-revisions) | Subversion: one path at two revisions. Commit and parent: Git and Mercurial. Since branch point: Git. Only two Git commits copy just the changed files. Perforce is tested with a stand-in `p4`, and was checked by hand with p4/p4d 2026.2 on macOS (I39). |
| F012 | SFTP and FTP: compare, save to the server, reload | released | 0.9.8 | `src/core/remote.rs`, `src/core/ftp.rs`, `src/core/remote_sync.rs` | `src/core/remote_sync.rs::what_changed_on_the_server_meanwhile_is_left_alone_and_reported`, `src/core/ftp.rs::ftps_asks_to_trust_an_unknown_certificate_and_refuses_a_changed_one` | [remote-sftp](user-guide.adoc#remote-sftp), [remote-security](user-guide.adoc#remote-security) |  |

## Text

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F013 | Side-by-side and one-column views, changed words and moved blocks marked | released | 0.9.0 | `src/core/diff.rs`, `src/ui/text_view.rs` | `src/core/diff.rs::detects_moved_lines`, `src/core/diff.rs::inline_word_diff`, `src/ui/gui_tests.rs::the_inline_view_moves_the_cursor_but_does_not_edit` | [text-comparison](user-guide.adoc#text-comparison), [inline-view](user-guide.adoc#inline-view) | The one-column view (0.9.7) is two-way only and for viewing. |
| F014 | Copying changes, editing, undo and redo | released | 0.9.0 | `src/ui/text_view.rs`, `src/core/edit.rs` | `src/ui/text_view.rs::copying_left_advances_and_refreshes_pending_edit_markers`, `src/ui/text_view.rs::redo_is_dropped_only_by_a_new_edit`, `src/ui/guide_workflow_tests.rs::one_change_is_copied_to_the_right_file_and_saved` | [editing-text](user-guide.adoc#editing-text) |  |
| F015 | Several text cursors (Ctrl+click, ⌘-click) | released | 0.9.8 | `src/ui/text_view.rs` | `src/ui/text_view.rs::ctrl_click_adds_and_removes_carets_in_both_layouts`, `src/ui/text_view.rs::overlapping_multi_caret_deletions_use_the_original_text_and_undo_once` | [multiple-cursors](user-guide.adoc#multiple-cursors) |  |
| F016 | Three-way automatic merge and the merge bar | released | 0.9.0 | `src/ui/text_view.rs` | `src/ui/text_view.rs::auto_merge_combines_text_and_each_independent_format_property`, `src/ui/gui_tests.rs::the_merge_bar_counts_conflicts_down_to_a_saved_result` | [three-way-merge](user-guide.adoc#three-way-merge) | The merge bar since 0.9.7. |
| F017 | Drafts and finalized merges, *Verify*, *Export evidence...* | 0.9.13 | 0.9.13 | `src/core/merge_session.rs`, `src/ui/text_view.rs` | `src/core/merge_session.rs::only_a_finalized_result_still_as_written_succeeds`, `src/ui/text_view.rs::verify_checks_the_unsaved_result_and_the_evidence_hides_paths_when_asked`, `src/ui/text_view.rs::a_stale_base_the_result_overwrites_does_not_block_finalize`, `tests/cli.rs::version_control_tools_keep_a_draft_unresolved_and_take_a_finished_merge`, `src/ui/guide_workflow_tests.rs::a_draft_is_saved_and_a_changed_input_accepted_before_the_merge_is_finalized`, `src/core/merge_changes.rs::exactly_what_was_not_added_or_decided_is_missing`, `src/ui/gui_tests.rs::finalizing_a_merge_offers_to_add_what_is_missing` | [safe-merge](user-guide.adoc#safe-merge) | P4V does not read the exit code; three files without `-o`, and a conflict file, always exit with 0. |
| F018 | Files with conflict markers, resolved side by side | released | 0.9.0 | `src/core/conflict.rs`, `src/ui/text_view.rs` | `src/core/conflict.rs::parse_conflict`, `src/core/conflict.rs::finds_markers_in_files` | [conflict-files](user-guide.adoc#conflict-files) |  |
| F019 | *Compare clipboard* | released | 0.9.8 | `src/ui/app.rs`, `src/ui/commands.rs` | `src/ui/gui_tests.rs::compare_clipboard_opens_the_clipboard_text_on_the_left_and_a_blank_right_side` | [first-comparison](user-guide.adoc#first-comparison) |  |
| F020 | Ignore options, compare rules and number tolerance | released | 0.9.0 | `src/core/diff.rs`, `src/core/rules.rs` | `src/core/diff.rs::comment_changes_ignored`, `src/core/diff.rs::numbers_within_tolerance_and_filtered_blocks_ignored` | [compare-options](user-guide.adoc#compare-options), [compare-rules](user-guide.adoc#compare-rules) | Rules files and number tolerance since 0.9.3. |
| F021 | Syntax colors, find and replace, bookmarks, same-text highlights | released | 0.9.0 | `src/ui/text_view.rs`, `src/ui/syntax.rs` | `src/ui/text_view.rs::find_takes_the_selected_text_or_selects_the_last_query`, `src/ui/text_view.rs::kept_highlights_follow_the_line_the_find_and_the_same_text` | [syntax-highlighting](user-guide.adoc#syntax-highlighting), [same-text](user-guide.adoc#same-text) | Bookmarks since 0.9.2; same-text highlights since 0.9.11. |
| F022 | CSV and TSV tables: key columns, delimiters, cell editing | released | 0.9.0 | `src/core/table.rs`, `src/core/table_match.rs` | `src/core/table.rs::a_csv_delimiter_is_read_from_its_first_line`, `src/core/table_match.rs::composite_keys_do_not_collide_and_take_unicode_and_spaces`, `src/core/table.rs::records_copied_between_delimiters_are_written_with_the_destination_s`, `src/ui/guide_workflow_tests.rs::records_matched_by_key_show_the_changes_within_a_tolerance` | [table-compare](user-guide.adoc#table-compare), [table-keys](user-guide.adoc#table-keys) | Positional above 2,000,000 records. |
| F023 | Synchronization points | released | 0.9.5 | `src/core/diff.rs`, `src/ui/text_view.rs` | `src/core/diff.rs::sync_points_put_their_lines_on_one_row`, `src/ui/text_view.rs::sync_points_align_picked_lines_and_follow_edits` | [sync-points](user-guide.adoc#sync-points) |  |
| F024 | *Compact* and *Aligned* layouts, the sides scrolling together | released | 0.9.6 | `src/config.rs`, `src/ui/app.rs` | `src/ui/gui_tests.rs::text_layout_settings_apply_immediately_and_keep_merge_content_correct`, `src/ui/text_view.rs::compact_panes_preserve_real_lines_and_wrapped_segments_in_two_and_three_way_views` | [text-comparison](user-guide.adoc#text-comparison) | No test checks the scrolling itself. |

## Other file types

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F025 | Hexadecimal view, byte editing and *Moved blocks* | released | 0.9.0 | `src/core/binary.rs`, `src/ui/binary_view.rs` | `src/ui/binary_view.rs::moved_blocks_navigate_without_editing_and_refresh_after_edits_and_undo`, `src/ui/binary_view.rs::typing_digits_and_text_edits_the_chosen_side`, `src/ui/guide_workflow_tests.rs::blocks_that_an_extra_byte_moved_are_counted_in_the_firmware` | [binary-comparison](user-guide.adoc#binary-comparison) | Shifts of up to 128 bytes, or blocks of 16 bytes or more; large files are sampled; 1,024 blocks per pair. Editing and moved blocks since 0.9.8. |
| F026 | Image views, and *Line up moved rows* | released, changed in 0.9.13 | 0.9.0 | `src/core/image_cmp.rs`, `src/core/image_save.rs`, `src/ui/image_view.rs` | `src/core/image_cmp.rs::lined_up_rows_leave_out_what_only_moved`, `src/ui/image_view.rs::lined_up_rows_frame_each_image_in_its_place`, `src/ui/guide_workflow_tests.rs::moved_rows_are_lined_up_when_the_option_is_on`, `src/ui/format_tests.rs::each_image_format_is_saved_as_the_formats_page_says`, `src/core/image_save.rs::a_jpeg_file_keeps_its_quality_its_profile_and_its_rotation`, `tests/cli.rs::images_are_compared_by_their_pixels` | [image-comparison](user-guide.adoc#image-comparison) | *Line up moved rows* is new in 0.9.13: images of the same width, and not past about 11,000 rows. Up to 0.9.12 a changed JPEG image could not be saved, and the command line did not compare pixels. First frame or page only. |
| F027 | Text of PDF, Word, PowerPoint, OpenDocument, RTF and Excel files | released | 0.9.8 | `src/core/extract/mod.rs`, `src/core/extract/pdf.rs` | `src/ui/gui_tests.rs::documents_and_spreadsheets_are_compared_as_their_text_and_stay_read_only`, `src/ui/format_tests.rs::documents_take_in_what_the_formats_page_says_around_their_text`, `src/core/extract/mod.rs::the_tracked_changes_of_an_opendocument_text_are_read_as_accepted` | [documents](user-guide.adoc#documents), [documents-limits](user-guide.adoc#documents-limits) | Read-only; `.doc`, `.xls` and `.ppt` are not read. PowerPoint since 0.9.11. |
| F028 | ELF programs by their headers, sections and symbols | released | 0.9.8 | `src/core/extract/mod.rs` | `src/core/extract/mod.rs::an_elf_program_lists_its_segments_and_its_symbols_by_name`, `src/core/extract/mod.rs::an_elf_program_is_read_as_its_header_and_sections` | [documents](user-guide.adoc#documents) | 4,096 sections and 100,000 symbols. |
| F029 | Workbooks in the Table view, a sheet by key, merged cells | released | 0.9.8 | `src/ui/text_view.rs`, `src/core/extract/mod.rs` | `src/ui/text_view.rs::worksheet_key_compare_uses_only_its_records_and_reports_its_key`, `src/ui/text_view.rs::workbook_merge_geometry_survives_alignment_without_changing_values` | [table-compare](user-guide.adoc#table-compare), [documents](user-guide.adoc#documents) | *Compare this sheet by key* since 0.9.11. |
| F030 | Jupyter notebooks, cell by cell, without outputs | released | 0.9.8 | `src/core/extract/notebook.rs`, `src/core/extract/mod.rs` | `src/core/extract/mod.rs::a_notebook_is_read_as_its_cells_without_their_outputs`, `src/core/extract/mod.rs::the_report_notebook_sample_differs_only_in_its_source_not_its_outputs` | [documents](user-guide.adoc#documents) | 20,000 cells; read-only. |
| F031 | Formatted view of Word, PowerPoint, PDF and Excel files | released | 0.9.8 | `src/core/extract/markdown.rs`, `src/ui/text_view.rs` | `src/core/extract/markdown.rs::sheets_are_tables_with_merged_cells_and_formatted_values`, `src/core/extract/markdown.rs::a_powerpoint_formatted_view_has_slide_headings_and_image_fingerprints` | [documents-formatted](user-guide.adoc#documents-formatted) | Not for `.odt`, `.rtf` or `.ods`. Untagged PDFs show inferred structure since 0.9.9. |
| F032 | Web pages: Formatted, Text, HTML and Resources | released | 0.9.1 | `src/core/web.rs`, `src/core/web_markdown.rs`, `src/ui/markdown_view.rs` | `src/ui/markdown_view.rs::pictures_load_from_where_the_page_is`, `src/core/web.rs::text_shows_pictures_by_their_alt_text` | [web-comparison](user-guide.adoc#web-comparison), [web-formatted](user-guide.adoc#web-formatted) | No JavaScript is run; pages behind a sign-in are not supported. |

## Reports and saved work

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F033 | HTML, XML, slideshow, CSV and text reports | released | 0.9.0 | `src/core/html_report.rs`, `src/core/slideshow.rs`, `src/core/xml_report.rs` | `src/core/html_report.rs::review_progress_annotates_html_without_decision_entries`, `src/core/slideshow.rs::text_slideshows_have_a_slide_per_difference`, `src/core/xml_report.rs::text_reports_list_each_difference_with_its_lines` | [html-reports](user-guide.adoc#html-reports), [other-reports](user-guide.adoc#other-reports), [slideshows](user-guide.adoc#slideshows) | A slideshow has at most 2,000 slides. XML and slideshows since 0.9.5. |
| F034 | PDF reports and printing, with CJK fonts embedded | released | 0.9.8 | `src/core/pdf_report.rs` | `src/core/pdf_report.rs::chinese_japanese_and_korean_text_is_embedded_when_a_font_has_it`, `src/core/pdf_report.rs::a_report_explains_its_signs_and_names_the_sides_on_each_page` | [pdf-reports](user-guide.adoc#pdf-reports) |  |
| F035 | Unified patches: create and apply | released | 0.9.0 | `src/core/patch.rs` | `src/core/patch.rs::parses_and_applies_unified_diffs_with_offsets`, `src/ui/gui_tests.rs::patches_are_generated_and_applied_for_review` | [patches](user-guide.adoc#patches) | Applying since 0.9.2. |
| F036 | Projects, saved comparisons and portable folder reviews | released | 0.9.2 | `src/core/project.rs`, `src/core/saved.rs`, `src/core/review.rs` | `src/core/project.rs::saves_loads_and_reads_winmerge_projects`, `src/core/saved.rs::saves_and_loads_sides_with_bookmark_comments`, `src/core/review.rs::portable_folder_review_carries_bytes_options_and_comments` | [projects](user-guide.adoc#projects), [saved-comparisons](user-guide.adoc#saved-comparisons), [folder-reviews](user-guide.adoc#folder-reviews) |  |
| F037 | Named workspaces | released | 0.9.8 | `src/ui/app.rs`, `src/config.rs` | `src/ui/gui_tests.rs::a_workspace_saves_the_open_tabs_by_name_and_reopens_them_later`, `src/config.rs::workspaces_saved_by_another_instance_are_kept`, `src/ui/gui_tests.rs::saving_a_workspace_during_revision_capture_keeps_the_saved_order` | [workspaces](user-guide.adoc#workspaces) | The menu lists the first 15. Tabs of temporary copies are left out; two-revision tabs are kept. |
| F038 | Crash recovery and *Operation History* | released, changed in 0.9.13 | 0.9.8 | `src/core/recovery.rs`, `src/core/operation_history.rs`, `src/core/merge_journal.rs` | `src/core/operation_history.rs::list_includes_unfinished_sync_and_abandoned_session`, `src/core/merge_journal.rs::recovery_undoes_a_created_file_and_restores_a_replaced_one`, `tests/cli.rs::merge_recovery_with_nothing_to_undo_succeeds` | [recovery](user-guide.adoc#recovery), [operation-history](user-guide.adoc#operation-history) | *Operation History* since 0.9.12; unfinished folder merges are new in 0.9.13, and no test lists one there. |
| F039 | Settings transfer (`.oxsettings`) | 0.9.13 | 0.9.13 | `src/settings_transfer.rs`, `src/ui/app.rs` | `src/settings_transfer.rs::portable_preferences_round_trip_without_history`, `src/settings_transfer.rs::older_import_backups_are_removed`, `src/ui/guide_workflow_tests.rs::exported_settings_are_imported_over_others_with_a_backup` | [settings-transfer](user-guide.adoc#settings-transfer) |  |
| F040 | Shareable change locations (`oxidemerge:v1:`) | released | 0.9.12 | `src/core/change_explorer.rs`, `src/ui/app.rs` | `src/core/change_explorer.rs::location_round_trips_and_rejects_absolute_paths`, `src/ui/gui_tests.rs::copy_change_location_and_goto_paste_selects_the_hunk` | [moving-between-differences](user-guide.adoc#moving-between-differences) |  |

## Review and analysis

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F041 | Merge verification of a text or folder merge | released | 0.9.6 | `src/core/merge_validation.rs`, `src/ui/merge_verification.rs` | `src/core/merge_validation.rs::plans_are_deterministic_and_validate_saved_bytes_not_only_lines`, `src/core/merge_validation.rs::folder_plan_verifies_retained_deleted_created_and_merged_outputs_and_source_drift` | [merge-verification](user-guide.adoc#merge-verification), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | Mechanical checks only: it never shows that a merge is correct. |
| F042 | Semantic comparison of JSON, XML, TOML and YAML | released | 0.9.6 | `src/core/semantic.rs`, `src/core/semantic/write.rs` | `src/core/semantic.rs::json_numbers_compare_by_value`, `src/ui/gui_tests.rs::semantic_three_way_shows_conflicts_and_takes_a_side_into_the_middle`, `src/core/folder.rs::structured_files_equal_by_structure_are_identical_only_when_asked`, `src/ui/guide_workflow_tests.rs::a_key_pairs_the_elements_of_an_array_in_the_semantic_view` | [semantic](user-guide.adoc#semantic), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | Without a key, an array item is marked moved only when the arrays hold the same items in another order. |
| F043 | Preview and merge non-conflicting semantic changes | released | 0.9.11 | `src/core/semantic/three_way.rs`, `src/ui/text_view.rs` | `src/core/semantic/three_way.rs::batch_combines_independent_edits_without_reapplying_or_overwriting` | [semantic](user-guide.adoc#semantic), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | Conflicts, ambiguous matches, moves, positional insertions and removals, and values already edited are left out. |
| F044 | Aligned Tree view of structured files | released | 0.9.8 | `src/core/semantic/xml_tree.rs`, `src/ui/xml_tree_view.rs` | `src/core/semantic/xml_tree.rs::search_finds_text_and_an_xpath_subset`, `src/core/semantic/xml_tree.rs::a_key_rule_pairs_reordered_books_with_one_change_and_one_move` | [tree](user-guide.adoc#tree), [analysis guide](analysis-guide.md#tree-view) | Automatic `id`, `name` or `key` pairing needs a unique value on every element. |
| F045 | Review workspace (`.oxmreview`) | released | 0.9.6 | `src/core/review_state.rs`, `src/core/review.rs` | `src/core/review_state.rs::stale_decisions_are_never_silently_reaccepted`, `src/core/review_state.rs::every_file_stands_in_one_place_and_changed_files_are_to_review_again` | [review-workspace](user-guide.adoc#review-workspace), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | The reviewer name is free text, not a verified identity. |
| F046 | Release summary and compare baselines | released | 0.9.6 | `src/core/baseline.rs`, `src/ui/baseline_panel.rs` | `src/core/baseline.rs::renames_with_edits_are_suspected_only_on_a_clear_match_and_can_be_split`, `src/core/baseline.rs::a_review_snapshot_compares_with_a_folder` | [baselines](user-guide.adoc#baselines), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | Renames with edits are only suspected. A two-revision compare cannot be a side. |
| F047 | Potential impact, *exact* and *heuristic* | released | 0.9.6 | `src/core/impact.rs`, `src/core/impact/syntax.rs` | `src/core/impact.rs::imports_resolving_to_changed_files_are_exact_and_text_matches_heuristic`, `src/core/impact.rs::changed_functions_and_types_imported_by_name_are_exact_and_other_uses_heuristic` | [impact](user-guide.adoc#impact), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | *Exact* only where a file imports the changed definition by name; no types are resolved. |

## Interface and integration

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F048 | Light and dark themes, high contrast and density | released | 0.9.0 | `src/config.rs`, `src/ui/theme.rs` | `src/ui/theme.rs::high_contrast_look_strengthens_the_diff_colors`, `src/ui/gui_tests.rs::each_density_sets_the_heights_of_toolbars_tabs_rows_and_the_status_bar` | [options](user-guide.adoc#options) | High contrast and density since 0.9.7. |
| F049 | *Reduce motion* | released, unverified | 0.9.7 | `src/config.rs` | none | [options](user-guide.adoc#options) | No test checks it. |
| F050 | Horizontal or vertical tabs | released | 0.9.11 | `src/ui/app.rs`, `src/config.rs` | `src/config.rs::tab_layout_defaults_round_trip_and_bad_values_keep_the_other_settings`, `src/ui/gui_tests.rs::tab_layout_switch_keeps_the_comparison_and_options_cancel_restores_it` | [options](user-guide.adoc#options) |  |
| F081 | *Focus on differences* (Alt+F): the comparison without tabs and location pane | released | 0.9.11 | `src/ui/app.rs` | `src/ui/gui_tests.rs::focus_on_differences_hides_the_tabs_until_escape` | [first-comparison](user-guide.adoc#first-comparison), [keyboard-shortcuts](user-guide.adoc#keyboard-shortcuts) | Not in the *Formatted* view. |
| F051 | Theme editor, theme files, SourceGit and KDE Plasma themes | released | 0.9.11 | `src/ui/theme_editor.rs`, `src/ui/theme_file.rs`, `src/ui/theme_import.rs`, `assets/themes` | `src/ui/theme_file.rs::exported_themes_import_as_they_were`, `src/ui/theme_import.rs::sourcegit_themes_import_into_the_appearance_they_are_for` | [theme-editor](user-guide.adoc#theme-editor) |  |
| F052 | Command search (Ctrl+K, ⌘K) | released | 0.9.7 | `src/ui/commands.rs`, `src/ui/palette.rs` | `src/ui/palette.rs::word_starts_and_runs_score_higher`, `src/ui/gui_tests.rs::the_inline_view_keeps_navigation_and_copying` | [keyboard-shortcuts](user-guide.adoc#keyboard-shortcuts) |  |
| F053 | Eleven interface languages | released | 0.9.8 | `src/i18n.rs`, `lang` | `src/i18n.rs::all_languages_have_all_keys`, `src/i18n.rs::language_files_fall_back_to_english_for_broken_entries` | [options](user-guide.adoc#options) | Machine-assisted translations, not reviewed by native speakers. |
| F054 | Git `difftool` and `mergetool` | released, changed in 0.9.13 | 0.9.2 | `src/main.rs`, `src/core/merge_session.rs` | `tests/cli.rs::version_control_tools_keep_a_draft_unresolved_and_take_a_finished_merge`, `src/core/merge_session.rs::only_a_finalized_result_still_as_written_succeeds` | [git](user-guide.adoc#git), [safe-merge](user-guide.adoc#safe-merge) | 0.9.12 always exits with 0 from a merge Git starts. |
| F055 | Subversion `--diff-cmd` and `merge-tool-cmd` | released, changed in 0.9.13 | 0.9.8 | `src/core/vcs.rs`, `src/main.rs` | `tests/cli.rs::diff_style_labels_title_the_sides_and_descriptions_win_over_them`, `src/core/vcs.rs::external_merge_reads_subversion_and_perforce_orders` | [other-vcs](user-guide.adoc#other-vcs) |  |
| F056 | Mercurial `extdiff` and `merge-tools` | released, changed in 0.9.13 | 0.9.8 | `src/main.rs` | `tests/cli.rs::version_control_tools_keep_a_draft_unresolved_and_take_a_finished_merge` | [other-vcs](user-guide.adoc#other-vcs) |  |
| F057 | Perforce `P4DIFF`, `P4MERGE` and P4V | released, changed in 0.9.13, partial | 0.9.8 | `src/core/vcs.rs`, `src/core/merge_session.rs` | `src/core/vcs.rs::external_merge_reads_subversion_and_perforce_orders` | [other-vcs](user-guide.adoc#other-vcs) | No test runs `p4 resolve`; it was checked by hand with p4/p4d 2026.2 on macOS (I40). P4V does not read the exit code. |
| F058 | *Select Left*, *Select Middle* and `--register-shell` | released | 0.9.0 | `src/shell.rs`, `src/main.rs` | `src/shell.rs::select_middle_needs_a_left_side`, `src/shell.rs::gathers_the_items_of_one_selection` | [file-manager](user-guide.adoc#file-manager) | *Select Left* and *Select Middle* since 0.9.2. |
| F059 | Windows Explorer context menu | released, unverified | 0.9.0 | `src/shell.rs` | none | [file-manager](user-guide.adoc#file-manager) | No test writes the registry entries. |
| F060 | macOS Finder Quick Actions and Services | released | 0.9.2 | `src/shell.rs` | `src/shell.rs::writes_finder_quick_actions` | [file-manager](user-guide.adoc#file-manager) | The test runs on macOS only. |
| F061 | Nautilus, Nemo and Dolphin menu entries | released | 0.9.2 | `src/shell.rs` | `src/shell.rs::writes_linux_file_manager_entries` | [file-manager](user-guide.adoc#file-manager) | The test does not run on Windows or macOS. |

## Command line

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F062 | Compare options: `-r`, `-f`, `-t`, `--ignore-case` and the other ignore options, `--structured`, `--rules`, `-L` | released | 0.9.0 | `src/main.rs`, `src/core/filter.rs` | `tests/cli.rs::folder_compares_list_and_report_the_differences`, `tests/cli.rs::web_pages_compare_as_text_without_a_browser`, `tests/cli.rs::structured_files_compare_by_structure_in_folders_and_three_ways`, `tests/cli.rs::diff_style_labels_title_the_sides_and_descriptions_win_over_them` | [command-line](user-guide.adoc#command-line) |  |
| F063 | Reports, PDF layout, slideshows and patches: `--report`, `--slideshow`, `--patch` | released | 0.9.0 | `src/main.rs`, `src/core/report.rs`, `src/core/patch.rs` | `tests/cli.rs::reports_are_written_as_xml_and_slideshows`, `tests/cli.rs::pdf_reports_are_written_for_text_and_folder_compares`, `tests/cli.rs::patches_are_written_in_each_style`, `tests/cli.rs::folder_patches_cover_every_changed_text_file` | [command-line](user-guide.adoc#command-line), [reports](user-guide.adoc#reports) |  |
| F064 | `-o` merge output and the exit codes 0, 1 and 2 | released, changed in 0.9.13 | 0.9.0 | `src/main.rs`, `src/core/merge_session.rs` | `tests/cli.rs::text_compares_exit_with_whether_files_differ`, `tests/cli.rs::errors_exit_with_2_and_name_the_file`, `src/ui/text_view.rs::merges_into_the_output_file_like_git_mergetool` | [scripting](user-guide.adoc#scripting), [safe-merge](user-guide.adoc#safe-merge) | From 0.9.13 a merge with `-o` exits with 0 only when finalized. |
| F065 | WinMerge-style switches on Windows | released, unverified | 0.9.0 | `src/main.rs` | none | [command-line](user-guide.adoc#command-line) | No test runs the mapping, which applies on Windows only. |
| F066 | Analysis options: `--merge-plan`, `--validate-merge`, `--semantic`, `--review-summary`, `--baseline-left`, `--impact` | released | 0.9.6 | `src/main.rs`, `src/core/analysis.rs` | `tests/cli.rs::semantic_merge_validation_and_release_analysis_are_opt_in_and_read_only`, `src/core/analysis.rs::report_cannot_replace_an_input_or_a_file_inside_an_input_root`, `tests/cli.rs::review_summary_accepts_version_one_archives_without_original_sources`, `tests/cli.rs::release_git_sources_record_immutable_commits_and_leave_the_working_tree_alone` | [analysis-command-line](user-guide.adoc#analysis-command-line) |  |
| F067 | Synchronization: `--sync-plan`, `--sync-apply`, `--sync-links`, `--sync-recover` | released | 0.9.8 | `src/main.rs`, `src/core/folder_sync.rs` | `tests/cli.rs::folders_are_synchronized_from_a_plan_checked_again_before_applying`, `src/core/folder_sync.rs::a_plan_made_again_after_a_file_was_only_touched_agrees` | [folder-sync](user-guide.adoc#folder-sync), [scripting](user-guide.adoc#scripting) | `--sync-links` on macOS and Linux only. |
| F068 | `--merge-recover` | 0.9.13 | 0.9.13 | `src/main.rs`, `src/core/merge_journal.rs` | `tests/cli.rs::merge_recovery_with_nothing_to_undo_succeeds`, `src/core/merge_journal.rs::recovery_undoes_a_created_file_and_restores_a_replaced_one` | [scripting](user-guide.adoc#scripting), [operation-history](user-guide.adoc#operation-history) |  |
| F069 | Job files: `--job`, `--yes`, inputs and the JSON summary | released | 0.9.8 | `src/main.rs`, `src/core/job.rs` | `tests/cli.rs::a_sync_job_changes_nothing_without_yes_and_stops_the_jobs_after_it`, `tests/cli.rs::jobs_go_on_after_a_failure_only_when_asked_and_large_deletions_need_leave` | [jobs](user-guide.adoc#jobs) | `${input:NAME}` since 0.9.12. |
| F070 | `--dry-run` | released | 0.9.12 | `src/main.rs`, `src/core/job.rs` | `src/core/job.rs::preview_lists_resolved_inputs_and_marks_when_yes_is_required` | [jobs](user-guide.adoc#jobs) |  |
| F071 | *Save as job...* and *Run job...* | released, changed in 0.9.13 | 0.9.8 | `src/ui/job_dialog.rs`, `src/ui/folder_view.rs`, `src/ui/app.rs` | `src/ui/job_dialog.rs::a_saved_compare_job_runs_and_writes_its_report_beside_the_job_file`, `src/ui/job_dialog.rs::a_job_writing_outside_its_folder_asks_and_runs_the_file_as_agreed`, `src/ui/folder_view.rs::a_job_names_no_temporary_copy_but_reads_a_working_folders_revision_again` | [jobs-in-the-program](user-guide.adoc#jobs-in-the-program) | A folder compared with a revision can be saved from 0.9.13; two revisions, a web page or an archive cannot. |
| F082 | `oxidemerge.com`: PowerShell and the `cmd` prompt wait for OxideMerge on Windows | 0.9.13 | 0.9.13 | `launcher/src/main.rs`, `src/console.rs` | `launcher/tests/launcher.rs::the_exit_code_the_output_and_the_quotes_of_the_arguments_come_through`, `launcher/tests/launcher.rs::a_caller_that_takes_the_output_waits_for_the_window_to_close`, `launcher/src/main.rs::a_command_typed_at_the_cmd_prompt_is_told_from_one_in_a_batch_file` | [windows-shells](user-guide.adoc#windows-shells) | The tests in `launcher/tests` run on Windows only. `scripts/launcher-smoke.ps1` runs the release build from both shells. That the prompt comes back when a window opens, and that the window outlives the terminal, was checked by hand on Windows 11 Arm64. |

## Configuration

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F072 | Settings file and `OXIDEMERGE_CONFIG_DIR` | released | 0.9.0 | `src/config.rs` | `src/config.rs::unreadable_settings_are_kept` | [configuration](user-guide.adoc#configuration) | `OXIDEMERGE_CONFIG_DIR` since 0.9.4. |
| F073 | Portable mode (`oxidemerge.json` beside the program) | released, unverified | 0.9.0 | `src/config.rs` | none | [portable-configuration](user-guide.adoc#portable-configuration) | No test checks it. Tried by hand on macOS on December 21, 2026: settings were read and saved beside the program, and a synchronization kept its journal in the user's folder. |
| F074 | Filters: masks and WinMerge `.flt` files | released | 0.9.0 | `src/core/filter.rs` | `src/core/filter.rs::mask_filter`, `src/core/filter.rs::flt_filter` | [filters](user-guide.adoc#filters) |  |
| F075 | Compare rules files (`.oxrules`) | released | 0.9.3 | `src/core/rules.rs` | `src/core/rules.rs::import_and_export`, `src/core/rules.rs::save_list_find` | [compare-rules](user-guide.adoc#compare-rules), [add-rule](user-guide.adoc#add-rule) |  |
| F076 | Language files of your own | released | 0.9.0 | `src/i18n.rs` | `src/i18n.rs::language_files_fall_back_to_english_for_broken_entries`, `src/i18n.rs::translations_keep_placeholders` | [configuration](user-guide.adoc#configuration) | English for missing or broken entries since 0.9.4. |

## Claimed as limitations or in the comparison only

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F077 | *Auto merge folders...*: three folders merged into the middle one | released, changed in 0.9.13 | 0.9.3 | `src/core/folder_merge.rs`, `src/core/merge_journal.rs` | `src/ui/gui_tests.rs::folder_merges_are_previewed_then_carried_out`, `src/ui/gui_tests.rs::folder_merges_leave_alone_what_changed_meanwhile`, `src/ui/guide_workflow_tests.rs::an_interrupted_folder_merge_is_undone_from_the_operation_history` | [folder-merge](user-guide.adoc#folder-merge) | A moved file is a deletion and a copy. The journal that lets an interrupted merge be undone is new in 0.9.13. |
| F078 | Unpacker plugins (external converters) | released, changed in 0.9.13 | 0.9.0 | `src/core/unpacker.rs` | `src/core/unpacker.rs::file_names_are_never_run_as_commands`, `src/core/unpacker.rs::rejects_partial_failures_excess_output_timeouts_and_cancellation`, `src/ui/gui_tests.rs::images_that_a_plugin_reads_open_as_its_text` | [unpackers](user-guide.adoc#unpackers) | Needs a program you install; 30 seconds and 16 MiB for each conversion; read-only. Up to 0.9.12 a tab showed images without the plugin. |
| F079 | *Word wrap* | released | 0.9.2 | `src/ui/text_view.rs` | `src/ui/text_view.rs::compact_panes_preserve_real_lines_and_wrapped_segments_in_two_and_three_way_views`, `src/ui/text_view.rs::wraps_after_spaces_and_counts_wide_chars_twice` | [text-comparison](user-guide.adoc#text-comparison) |  |
| F080 | *Keep a .bak copy when saving over a file* | released | 0.9.2 | `src/core/fsutil.rs`, `src/core/folder_merge.rs` | `src/core/fsutil.rs::a_failed_save_keeps_the_previous_backup`, `src/core/folder_merge.rs::replaced_files_are_kept_as_backups` | [saving-files](user-guide.adoc#saving-files) | Off by default; one backup, replaced by the next save; not in archives or fetched remote folders. |

## Feature comparison rows

What supports the OxideMerge rating of each row of the
[feature comparison](OxideMerge_Feature_Comparison.md). A row rated ❌ is *not supported*; any other
rests on at least one capability in the last release. A row marked ᴺ rests on something that only
0.9.13 has, and ❌ᴺ on nothing else.

| Comparison rows | Evidence |
|---|---|
| Windows; macOS; Linux | `.github/workflows/ci.yml` runs the tests on all three |
| Open source; Free to use | `LICENSE` |
| Portable execution | F073 |
| Dark / Light theme | F048 |
| Color themes (editor, theme files) | F051 |
| High-contrast and color-blind options | F048, F051 |
| Settings export and import | F039 |
| Command search | F052 |
| Vertical tab list | F050 |
| Recovery of open comparisons after a crash | F038 |
| Multiple languages | F053, F076 |
| Command-line interface | F062, F063, F064 |
| File manager integration | F058, F059, F060, F061 |
| Printing; PDF report | F034 |
| Backup copy when saving | F080 |
| Two-way file comparison; Three-way file comparison; Two-way folder comparison; Three-way folder comparison; Content-based comparison | F001 |
| Three-way merge | F016 |
| Side-by-side comparison; Inline / unified differences; Word-level differences; Moved block detection | F013 |
| Syntax highlighting; Search and replace; Bookmarks | F021 |
| Inline editing; Undo / Redo | F014 |
| Word wrap | F079 |
| Ignore whitespace; Ignore line-ending differences; Ignore case; Ignore comments; Regex-based ignore rules | F020, F062 |
| Manual alignment points | F023 |
| Synchronized scrolling; Aligned row layout | F024 |
| Conflict marker resolution | F018 |
| Multi-cursor text editing | F015 |
| Clipboard text comparison | F019 |
| Recursive comparison; Folder filters; Copy between folders | F002, F074 |
| Compare two files with different names | F003 |
| File comparison docked in the folder comparison | F006 |
| Folder synchronization | F007, F008 |
| Two-way synchronization | F008 |
| Mirror synchronization; Update-only synchronization; Synchronization preview; Rename / move detection; Stale-file revalidation; Rollback on synchronization failure | F007 |
| Recovery journal | F007, F067 |
| Three-way folder merge | F077 |
| Remote folder comparison; FTP / SFTP; Remote file editing and upload (SFTP/FTP) | F012 |
| Binary comparison; Hex viewer; Binary editing; Binary moved-block detection | F025 |
| Image comparison; Image overlay; Image blink / swipe; Image difference view; Image color tolerance; Lining up inserted or moved image rows | F026 |
| CSV / TSV comparison; Table cell editing; Key-based row matching; Numeric tolerance | F022, F020 |
| Column matching by header name | F022 |
| PDF text comparison; Word DOCX comparison; PowerPoint PPTX comparison; OpenDocument and RTF comparison | F027, F031 |
| Excel XLSX comparison | F027, F029 |
| Formatted document content | F031 |
| Conversion through external programs | F078 |
| ELF binary structure comparison | F028 |
| HTML / web page comparison | F032 |
| ZIP / TAR / 7z / RAR comparison; Password-protected archives; Edit and save inside archives | F009 |
| Jupyter notebook cell-aware comparison | F030 |
| JSON structural comparison; XML structural comparison; YAML structural comparison; TOML structural comparison; Key-based array matching; Semantic three-way conflict resolution; Structure-aware folder comparison | F042 |
| Structural move detection | F042, F044 |
| Aligned tree viewer; XPath-style search; Source-linked tree navigation | F044 |
| Semantic three-way merge | F043 |
| HTML report; XML report; CSV summary; HTML difference slideshow | F033 |
| Patch generation; Patch application | F035 |
| Saved comparison projects | F036 |
| Review comments; Per-change review decisions; Portable review workspace | F045 |
| Merge verification | F041 |
| Release comparison summary | F046 |
| Potential change-impact analysis | F047 |
| Batch / scripted comparison | F063, F069 |
| Saved automation jobs | F069 |
| Named multi-tab workspaces | F037 |
| Git difftool; Git mergetool; Git folder comparison | F054 |
| Compare Git revisions; Compare Subversion revisions; Compare Mercurial revisions | F010 |
| Compare Perforce revisions | F011, F057 |
| Compare two revisions with each other | F011, F054 |
| Subversion integration | F010, F055 |
| Mercurial integration | F010, F056 |
| Perforce integration | F057 |
| Cloud storage integration; Registry comparison; Office layout fidelity; Customizable keyboard shortcuts; Folder snapshots without file contents; Audio file tags; Program version information | not supported |

## Documentation issues

Found while this register was made, with the evidence for each. None is open; record a new one
here with where it is, its evidence and the correction it needs.

Fixed on December 20, 2026:

- **I01.** `--help` showed clap's default value names for 19 options (`--report <REPORT>`,
  `--context <CONTEXT>`, `--lang <LANG>`) where the user guides wrote `<FILE>`, `<N>` and `<CODE>`.
  The options now have the guides' names, and the guides take the program's `<KIND>`, `<METHOD>`,
  `<STYLE>`, `<SCOPE>` and `<VCS>`.
- **I02.** `recovery.restore` and `recovery.discard` were in all 11 language files, and no code used
  them. They are removed.
- **I03.** `--dry-run` was in 0.9.12 (`git show v0.9.12:src/main.rs` declares `dry_run`, added in
  `3b00357`), but no changelog section named it. It is now listed under 0.9.12.
- **I04.** RAR archives and the inferred structure of untagged PDFs (both first at `v0.9.9`) and
  the semantic view's *Preview non-conflicting merge* and *Merge non-conflicting changes* (first at
  `v0.9.11`) had no changelog entry. They are now listed under those versions. Each of these
  entries, and I03's, says that it was added after the release.
- **I05.** The options test checked option names only, so I01 went unnoticed. A new test,
  `user_guides_give_each_option_its_value_and_default`, checks that the guides give each option the
  value name `--help` gives it, no value for a switch, and its default.

Fixed on December 21, 2026, when the feature comparison was checked row by row:

- **I06.** The comparison rated *Office layout fidelity* ◐ for OxideMerge, while the README and the
  [supported formats](supported-formats.md#documents-workbooks-and-presentations) say that layout is not
  compared, in 0.9.12 too. The rating is now ❌.
- **I07.** The comparison's note 10, both guides and both READMEs named only some of what portable
  use keeps beside the program. `src/core/recovery.rs`, `src/core/remote.rs` and
  `src/settings_transfer.rs` put more there, and `src/core/folder_sync.rs`,
  `src/core/merge_journal.rs` and `src/ui/theme_folder.rs` do not. They now say which is which.
- **I08.** *Rename / move detection* is ✅ without saying where: only a synchronization preview and a
  release summary find renamed files, not the folder list. The comparison has a new note 14.
- **I09.** This register had no row for automatic folder merges and unpacker plugins, which the
  README names, or for word wrap and backup copies, which the comparison rates. They are F077 to
  F080, and a test now fails when a comparison row has no evidence.
- **I10.** The comparison rates *Synchronized scrolling*, but the guides did not say that the sides of
  a text comparison scroll together. They do now; no test checks the scrolling itself.

Fixed on December 21, 2026, when the READMEs were shortened to an overview:

- **I11.** Both READMEs told new users to choose **Open a sample** on the start page. The button is
  *Sample* (`start.task_sample`).
- **I12.** Some details were only in the READMEs: how to check a download with `SHA256SUMS`, the
  packages Linux needs for the window, the crash with Mesa older than 21, what 0.9.12 returns to Git,
  naming a language file with `_name`, and that a web page's text shows a picture by its alt text. Both
  user guides now have them, and their *Known limitations* names the limits of documents and of
  Perforce that only the READMEs listed.

Fixed on December 21, 2026, when the guides' step-by-step workflows were written and tried:

- **I13.** Both guides said that a draft leaves a Git conflict unresolved, but not that the draft is
  lost: with `trustExitCode true`, `git mergetool` (checked with Git 2.56.1) puts its own conflicted
  file back after exit code 1. They now say so, and how to keep an unfinished merge.
- **I14.** The English guide told readers to turn on *Moved blocks* of a binary comparison, which is on
  by default (`binary_moved_blocks` in `src/config.rs`). Both guides now say that it is.
- **I15.** The changelog link at the top of the Traditional Chinese guide showed as an address, because a
  full-width semicolon stood right before it. The link test, which read the address and not how the
  page shows it, now fails on this.

Fixed on December 21, 2026, when the [supported formats](supported-formats.md) were checked against
the program. In I18 to I20 the program was changed too:

- **I16.** The image chapters said that the smaller of two images of one shape is scaled up.
  `scale_shared_aspect` in `src/ui/image_view.rs` scales the larger one down.
- **I17.** The formats page said that `--semantic` takes four formats by extension. Any other extension is
  read as JSON (`src/main.rs`). It also left out signed Office and VSIX packages, the 1 GiB a PDF may
  decode to, what `-o` does with a document or an archive, and that an image and a text file compare as
  text; and both guides gave GB for limits that are GiB.
- **I18.** The formats page said that a JPEG image loses quality each time it is saved. Up to 0.9.12
  it could not be saved at all, as the encoder takes no transparency and was handed it; Netpbm images were
  written as PAM for the same reason. No test saved anything but PNG. Both are fixed for 0.9.13, in
  `src/core/image_save.rs`.
- **I19.** Both guides said that deleted text is left out of `.odt` and `.rtf` files. Up to 0.9.12
  it was compared, with the names and dates of the changes of an `.odt` file. Fixed for 0.9.13 in
  `src/core/extract/mod.rs`. Footnotes, and the comments of an `.odt` or `.ods` file, are compared.
- **I20.** Both guides said to save a changed archive without saying how, and that *Save* writes a folder
  fetched from a server. Up to 0.9.12 *Save* was off in the tab that compares them, and only *Save all*
  wrote them. Fixed for 0.9.13 in `Menus::enabled` in `src/ui/app.rs`: the tests ran the command and did
  not press its key.
- **I21.** The window compared images by their pixels, and the command line read their bytes as text, or
  compared the bytes with `-t image`. In 0.9.13 it compares pixels too, in `src/main.rs`. The window
  also left out an unpacker plugin that reads images, which the user guide put first. Both now go by
  `src/core/unpacker.rs::are_images`.

Fixed on December 21, 2026, when the other products in the feature comparison were checked again:

- **I22.** Its note 13 said that Beyond Compare cannot save or import colors apart from its other
  settings. The help for *Export Settings* lists *Theme, Colors, Fonts* as a choice of its own. The
  rating and the note are corrected.
- **I23.** For Araxis Merge the comparison cited only the feature list and the release notes. Its
  manuals, one for Windows and one for macOS, say more. With both read, eight of its ratings changed,
  three of them to *Windows only*.
- **I24.** The comparison rated *integration* with a version control system and reading its revisions as one
  thing, so ✅ for Perforce read as though 0.9.12 could open its revisions. They are separate rows now.

Fixed on December 21, 2026, when every picture of the user guides was looked at in both languages. In
I27 and I28 the program was changed:

- **I25.** The picture of a conflict opened by `p4 resolve` showed the start page with *4 paths were
  given*. `scripts/doc-screenshots.sh` passed `--geometry`, and p4's four files are known for a merge
  only when they come alone. The recipe leaves it out now, and a window that shows an error gives no
  picture (`take_screenshot` in `src/ui/app.rs`).
- **I26.** In nine places the English guide's text for screen readers stopped at its first comma, and
  the rest became the picture's width and height. Such a text is in quotes now, and the picture test
  in `src/i18n.rs` fails without them, or without a caption.
- **I27.** The guides say that the search icon stays in a narrow window. In German and Spanish it did
  not, in the narrowest one: the room kept for the menus left out the icon, and was up to two
  points short for each title.
- **I28.** The picture of the narrowest window showed the status line running over the interface
  language. It is cut short before it now. The same look at narrow windows and large fonts found the
  start page's fields out of line, and the *Synchronize folders* buttons out of a short window.

Fixed on December 21, 2026, when the statements about speed and memory were checked against the
program and measured:

- **I29.** The guides' *Performance* section said that every text comparison of 32 MB or more opens in
  the background with *Cancel*. A file opened from a folder comparison, a merge with an output file, a
  comparison with a side missing or with a restored session, and a document read as text open in the
  window itself, as every binary and image comparison does (`opens_in_background` in
  `src/ui/app.rs`). Both guides say so now.
- **I30.** The [benchmarks](benchmarks.md) put three machines side by side without saying that they
  ran three different commits a week apart, and gave no memory, first view or cancelling for a text
  comparison. The analysis guide said that nothing measured what hashing adds to a folder merge.

Fixed on December 21, 2026, when the maintenance checks were written:

- **I31.** *View → Focus on differences* (Alt+F, first at `v0.9.11`) was in no guide and no changelog
  section. Both guides describe it now, it is listed under 0.9.11, and a new test,
  `user_guides_list_the_programs_shortcuts`, fails when a guide leaves out a key of the program. The
  macOS note above the shortcut tables also left out that Ctrl+Tab stays Control there.
- **I32.** `samples/README.md` did not say what `bundle.rar`, `left_conflict.txt` and
  `right_conflict.txt` are for, and most of the results it gives for the text samples had no test. It
  names every sample now, and `tests/cli.rs::samples_compare_as_their_readme_says` checks the results.

Fixed on December 21, 2026, when the shell examples were run on Windows 11 (Arm64) with PowerShell 5.1
and 7.7, `cmd` and Git Bash:

- **I33.** Both guides said to read `$LASTEXITCODE` after the command in PowerShell. The Windows
  release is a program with a window, which PowerShell and the `cmd` prompt do not wait for: the
  variable kept its old value, a redirected file stayed empty, and a script missed every difference.
  The Windows packages now have `oxidemerge.com`, which these shells wait for. The new section
  *PowerShell, cmd and Git Bash* says when each shell waits, has the script for continuous integration
  in PowerShell, and lists the arguments that the shells read differently.
  `tests/cli.rs::the_user_guides_ci_script_tells_identical_different_and_failed_apart` runs that script
  on Windows.
- **I34.** A new file could not be written on Windows where its path is longer than 260 characters: a
  report or patch failed with an error, while comparing and synchronizing the same folders worked.
  Fixed in `src/core/fsutil.rs`, with the test
  `files_are_written_and_copied_where_the_path_is_very_long`; both guides say what works there.
- **I35.** On Windows, `Ctrl+C` at the prompt that OxideMerge was started from, or closing that
  terminal, ended OxideMerge at once with its window open, without asking about unsaved changes. No
  document warned of it. The program leaves the console once its window is open (`src/console.rs`);
  checked by hand on Windows 11.
- **I36.** Both guides said that Linux puts its own title bar above the menus. GNOME gives a Wayland
  window none, and the program drew a bare dark strip without a title. It now draws a title bar in
  GNOME's style, with a patched copy of the library (`vendor/sctk-adwaita`; see
  [Patched title bar library](development.md#patched-title-bar-library)) that finds a font for the
  characters GNOME's title font lacks: `↔`, and Chinese, Japanese and Korean names. Checked on
  Ubuntu 26.04 (Arm64) with GNOME 50 and KDE Plasma's KWin 6.6.
- **I37.** On Linux, Chinese and Korean text was drawn with the Japanese shapes of Noto Sans CJK, so
  Traditional Chinese had `，` and `。` at the lower left. Fixed in `src/ui/fonts.rs`, with the test
  `noto_draws_each_language_with_the_shapes_of_its_region`.
- **I38.** On Windows, a maximized window did not fill the screen after the display scale went from
  200% to 100%: it lay 5 pixels past the top left corner, and left 5 pixels free at the right and 27
  at the bottom. winit moves the window itself then. Fixed in `src/ui/maximized.rs`; checked by hand
  on Windows 11 between 100% and 300%. The other windows were right at 100%, 125%, 150% and 200%:
  all the guides' pictures in both languages, and a window open during the change.
- **I39.** *Compare two revisions* with Perforce was only tested with a stand-in for `p4` that answered
  differently from a real server. With p4/p4d 2026.2, a folder with `@`, `#`, `%` or `*` in the name of
  one of its files could not be compared at all, a file added after the left revision was an error
  rather than an empty side, and the messages for a server that cannot be reached, or whose key is not
  trusted yet, left out the reason. With every system, a path that is in neither revision, such as a
  misspelled one, counted as identical (exit code 0), although both guides said otherwise. Fixed in
  `src/core/perforce.rs` and `src/core/vcs.rs`; the stand-in in `src/core/revisions.rs` now answers as
  the server does. On Windows, the copies of `//depot/proj` were called `depot`, as Windows takes such
  a path for a network share; fixed too. Checked on Windows 11 and Ubuntu 26.04 with a stand-in
  program that gives the server's answers, not with a server.
- **I40.** The steps for `p4 resolve` and P4V in both guides left out *Auto merge*. The middle pane
  starts as the base, so following them lost every change that did not conflict, with *No conflicts
  left* in the merge bar. They also said that p4 on macOS reports `--cli` in `P4DIFF` as *Execution
  Failed*; p4 2026.2 does not.
- **I41.** A merge could be finalized while changes that do not conflict were missing from its result,
  without a word about them: exit code 0 told Git, Subversion, Mercurial or Perforce that the file was
  resolved. *Finalize merge* now asks first, and *Verify* and its report count them. *Auto merge*
  chosen after a conflict was settled put the other side over the decision, because the settled
  result was taken for the base; it now goes by the base as it was when the merge opened. Both are in
  `src/core/merge_changes.rs`. Checked by hand on macOS, Windows 11 and Ubuntu 26.04 through
  `git mergetool`, with LF and CRLF, and with the four files that `p4 resolve` passes.
- **I42.** A folder sync plan could miss a same-size edit that put the modification time back, when
  it was made in the same tick of the file system's clock as the change before it: a few milliseconds
  on the Linux of the CI machines, a second on HFS+. The file counted as unchanged and was left out; nothing was
  overwritten, as each step reads the file again. `src/core/folder_sync.rs` now reads a file again
  unless its last change was at least three seconds before the compare.
- **I43.** With DejaVu Sans, which the program uses on a Linux without Noto Sans, four window tests
  failed on the CI machines. In the merge bar, *Take left*, *Take both* and *Take right* were in the
  *More tools* menu at 1280 points while the count of resolved conflicts kept its place; the count
  now gives way first. The start page's tasks took two lines in German, French and Spanish, and the
  *Options* dialog was wider than the smallest window in Russian. Checked on Ubuntu 26.04 with only
  that font.
- **I44.** On Windows in Traditional Chinese, Cyrillic text in the interface was thinner than the
  rest: Microsoft JhengHei UI has no Cyrillic, and egui's Ubuntu Light drew it. `src/ui/fonts.rs`
  now puts the usual interface font (Segoe UI on Windows) right after one that lacks letters, and
  its semibold in titles, scaled so that capitals are as tall: Segoe UI's are 7% shorter than those
  of Microsoft JhengHei UI at one size.

## Where documents overlap

Each topic has one owner, as [Which document says what](development.md#which-document-says-what)
says; the others summarize it and link there. These are the summaries most likely to go out of
step, and were checked against their owner for this register:

| Topic | Owner | Summaries |
|---|---|---|
| Finalizing a merge, and the exit code it gives each tool | [user guide](user-guide.adoc#safe-merge) | README *Why OxideMerge*, *Merge without losing work* and *Git*, the [analysis guide](analysis-guide.md#still-outside-this-implementation), the [feature comparison](OxideMerge_Feature_Comparison.md) |
| What each file type reads, edits and saves | [supported formats](supported-formats.md), checked against the program | README *Look inside structured data and documents* and *Known limitations*, the user guide's file type chapters, sections 4 and 5 of the [feature comparison](OxideMerge_Feature_Comparison.md) |
| Stopping a revision capture, its limits and the filters that run | [analysis guide](analysis-guide.md#still-outside-this-implementation), [SECURITY.md](../SECURITY.md) | the user guide's [troubleshooting](user-guide.adoc#ts-remote) |
| Command-line options | [user guide](user-guide.adoc#command-line), checked against `--help` | README *Command line* |
| How a program is installed, and the packages Linux needs | [user guide](user-guide.adoc#installation) and its [troubleshooting](user-guide.adoc#ts-install) | README *Installation* |
| Which tabs a workspace, a session, a job and crash recovery keep | [user guide](user-guide.adoc#workspaces) | README *Review and share changes* |
