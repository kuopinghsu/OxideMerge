# Feature evidence register

What each capability that the user guide, the README or the feature comparison claims rests on: whether it is in the last release, the code
that implements it, the automated tests that check it, and the document section that owns its
description. It is for maintainers and reviewers, in English only. See
[Which document says what](development.md#which-document-says-what) for the documents
themselves. The README is an overview and names only the main capabilities; the guide describes them
all.

**Reviewed:** December 22, 2026, against `main` at `59db29ba3060fcd9db0e5fe49e014c5f404525a9` and
the uncommitted changes of that day. **Version:** 0.9.14, not released. **Last release:** 0.9.13,
December 27, 2026, tag `v0.9.13` (`1128167306d62681d33915830bc32eefefe6916c`). **Release before it:** 0.9.12,
tag `v0.9.12` (`d6a8af0cb1b9d6ea0a231a86469bd26242f3b072`).

`make docs-check` checks this file: every row has a status below, every source file and test it
names exists, a row without a test is marked *unverified*, every link leads to a section that
exists, and [every row of the feature comparison](#feature-comparison-rows) has its evidence here. It does not check that a test still tests what the row says, or that a status is still
true: review a row when its capability changes, and the statuses at each release.

## Status

| Status | Meaning |
|---|---|
| `released` | In the 0.9.13 download. What is there since 0.9.12 or earlier was checked at tag `v0.9.12`, by its interface strings, command-line options or code. |
| `0.9.14` | Only on `main`. The README marks it *(0.9.14)*, and the user guides say that 0.9.14 is not released yet. |
| `changed in 0.9.14` | Released, but the documents describe behavior added after 0.9.13. |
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
| F004 | *Changes* column: how much of each file changed | released | 0.9.13 | `src/core/folder_statistics.rs`, `src/ui/folder_view.rs` | `src/core/folder_statistics.rs::every_value_records_the_method_options_and_sides_it_was_measured_under`, `src/core/folder_statistics.rs::moved_lines_reach_the_listing_the_calculation_and_the_xml_report`, `src/core/folder_statistics.rs::image_statistics_are_there_for_every_picture_format` | [folder-comparison](user-guide.adoc#folder-comparison) |  |
| F005 | *All differences* of a folder comparison in one tab | released | 0.9.3 | `src/ui/diffs_view.rs` | `src/ui/diffs_view.rs::kind_filter_and_change_entries_match_folder_status`, `src/ui/diffs_view.rs::copies_a_difference_undoes_it_and_saves_a_new_file` | [all-differences](user-guide.adoc#all-differences) |  |
| F006 | Docked preview that steps on to the next file and the next conflict | released | 0.9.8 | `src/ui/folder_view.rs` | `src/ui/gui_tests.rs::the_docked_file_compare_steps_through_differences_and_on_to_other_files`, `src/ui/folder_view.rs::next_conflict_goes_through_open_conflicts_of_the_files_both_sides_changed` | [folder-navigation](user-guide.adoc#folder-navigation) | Binary and image previews since 0.9.12, read-only. |
| F007 | Mirror and update synchronization, undone on failure or *Stop* | released | 0.9.8 | `src/core/folder_sync.rs`, `src/ui/sync_dialog.rs` | `src/core/folder_sync.rs::stopping_undoes_what_was_done`, `src/core/folder_sync.rs::a_file_renamed_in_the_source_shows_as_a_rename_and_is_moved`, `src/core/folder_sync.rs::a_source_file_changed_after_the_preview_is_refused`, `tests/cli.rs::folders_are_synchronized_from_a_plan_checked_again_before_applying` | [folder-sync](user-guide.adoc#folder-sync), [operation-history](user-guide.adoc#operation-history) | Files change one at a time; a rename across drives is a copy and a deletion; no watching for changes. |
| F008 | Two-way synchronization against a common ancestor folder | released | 0.9.11 | `src/core/folder_sync.rs`, `src/ui/sync_dialog.rs` | `src/core/folder_sync.rs::two_way_sync_reconciles_both_sides_and_recovers_one_transaction` | [folder-sync](user-guide.adoc#folder-sync) | Two local folders only. |
| F009 | Archives as folders, with passwords, written back when saved | released | 0.9.0 | `src/core/archive.rs`, `src/core/archive/rar.rs` | `src/core/archive.rs::password_protected_zips_open_with_their_password_and_stay_encrypted`, `src/core/archive.rs::rar_archives_are_not_written_back`, `src/ui/format_tests.rs::three_archives_merge_into_the_middle_one`, `src/ui/gui_tests.rs::save_writes_the_archives_of_the_tab_that_compares_them` | [archives](user-guide.adoc#archives), [archives-saving](user-guide.adoc#archives-saving), [archives-read-only](user-guide.adoc#archives-read-only) | RAR, signed packages and archives recognized only by content are read-only; split archives are not read. Up to 0.9.12 *Save* was off in the comparison's own tab, and only *Save all* wrote it. RAR since 0.9.9. |
| F010 | Compare with a Git, Subversion or Mercurial revision (`--rev`) | released, changed in 0.9.13 | 0.9.3 | `src/core/vcs.rs`, `src/core/vcs/changed.rs`, `src/core/git.rs` | `tests/cli.rs::format_regression_git_revision_checkout_modes`, `tests/cli.rs::subversion_working_copies_compare_with_their_revisions`, `tests/cli.rs::a_folder_is_compared_with_a_revision_by_its_changed_files`, `src/core/vcs/changed.rs::the_changed_files_are_all_that_differ`, `src/core/vcs/changed.rs::only_the_changed_files_are_copied` | [git-revision](user-guide.adoc#git-revision) | Not Perforce. Subversion and Mercurial since 0.9.8. Of a folder, only the changed files since 0.9.13; the tests of each system pass without checking anything where it is missing. |
| F011 | Compare two revisions (`--rev-left`, `--rev-right`, `--commit`, `--revision-scope`) | released, partial | 0.9.13 | `src/core/revisions.rs`, `src/core/vcs/between.rs`, `src/ui/revisions_dialog.rs` | `src/core/vcs/between.rs::the_changed_files_of_two_revisions_are_all_that_differ`, `src/core/vcs/between.rs::files_that_did_not_change_are_not_copied`, `src/core/revisions.rs::files_at_the_same_number_are_not_printed`, `src/core/revisions.rs::a_real_server_gives_all_that_differs_between_two_changelists`, `src/core/perforce.rs::workspace_files_are_named_as_perforce_has_them`, `tests/cli.rs::two_revisions_compare_without_the_working_copy`, `tests/cli.rs::submodules_are_left_out_of_both_sides_and_count_when_they_moved`, `tests/cli.rs::a_link_that_leads_out_counts_when_it_changed`, `tests/cli.rs::programs_that_a_repository_names_do_not_run`, `tests/cli.rs::a_broken_submodule_does_not_end_the_compare`, `tests/cli.rs::reports_replace_nothing_in_submodules_or_named_from_the_repository`, `tests/cli.rs::links_in_submodules_and_new_ones_count`, `tests/cli.rs::names_that_are_left_out_are_told_as_they_are`, `tests/cli.rs::reports_replace_no_file_by_another_spelling_of_its_name`, `tests/cli.rs::mercurial_subrepositories_count_when_they_moved`, `tests/cli.rs::submodules_count_when_edited_and_other_repositories_do_not`, `tests/cli.rs::names_that_git_has_with_accents_apart_are_found`, `tests/cli.rs::new_and_renamed_files_with_accents_are_found`, `tests/cli.rs::another_way_to_write_a_name_is_no_difference`, `tests/cli.rs::a_subversion_subrepository_with_externals_can_be_clean`, `tests/cli.rs::names_that_are_one_name_here_are_left_out_in_every_system`, `tests/cli.rs::perforce_paths_mean_what_they_mean_to_the_server`, `src/core/revisions.rs::a_real_server_gives_its_folders_and_files_at_each_revision`, `tests/cli.rs::a_perforce_workspace_is_found_by_its_settings_file`, `src/core/revisions.rs::the_merge_base_of_two_branches_is_the_left_side`, `tests/cli.rs::two_revision_changed_scope_compares_retargeted_symlinks`, `src/ui/guide_workflow_tests.rs::two_tags_are_compared_with_only_the_files_that_differ`, `tests/cli.rs::subversion_tags_are_sides_and_baselines` | [two-revisions](user-guide.adoc#two-revisions) | The Subversion test needs `svn` and passes without checking anything where it is missing. Commit and parent: Git and Mercurial. Since branch point: Git. With *Changed files only* just the changed files are copied, but for `INDEX`, `WORKTREE` and the Subversion folders that the guide names. Perforce is tested with a stand-in `p4`, and with a real server where `p4` and `p4d` are installed (I39, I45). |
| F012 | SFTP and FTP: compare, save to the server, reload | released | 0.9.8 | `src/core/remote.rs`, `src/core/ftp.rs`, `src/core/remote_sync.rs` | `src/core/remote_sync.rs::what_changed_on_the_server_meanwhile_is_left_alone_and_reported`, `src/core/ftp.rs::ftps_asks_to_trust_an_unknown_certificate_and_refuses_a_changed_one` | [remote-sftp](user-guide.adoc#remote-sftp), [remote-security](user-guide.adoc#remote-security) |  |

## Text

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F013 | Side-by-side and one-column views, changed words and moved blocks marked | released | 0.9.0 | `src/core/diff.rs`, `src/ui/text_view.rs` | `src/core/diff.rs::detects_moved_lines`, `src/core/diff.rs::inline_word_diff`, `src/ui/gui_tests.rs::the_inline_view_moves_the_cursor_but_does_not_edit` | [text-comparison](user-guide.adoc#text-comparison), [inline-view](user-guide.adoc#inline-view) | The one-column view (0.9.7) is two-way only and for viewing. |
| F014 | Copying changes, editing, undo and redo | released | 0.9.0 | `src/ui/text_view.rs`, `src/core/edit.rs` | `src/ui/text_view.rs::copying_left_advances_and_refreshes_pending_edit_markers`, `src/ui/text_view.rs::redo_is_dropped_only_by_a_new_edit`, `src/ui/guide_workflow_tests.rs::one_change_is_copied_to_the_right_file_and_saved` | [editing-text](user-guide.adoc#editing-text) |  |
| F015 | Several text cursors (Ctrl+click, ⌘-click) | released | 0.9.8 | `src/ui/text_view.rs` | `src/ui/text_view.rs::ctrl_click_adds_and_removes_carets_in_both_layouts`, `src/ui/text_view.rs::overlapping_multi_caret_deletions_use_the_original_text_and_undo_once` | [multiple-cursors](user-guide.adoc#multiple-cursors) |  |
| F016 | Three-way automatic merge and the merge bar | released, changed in 0.9.13 | 0.9.0 | `src/ui/text_view.rs` | `src/ui/text_view.rs::auto_merge_combines_text_and_each_independent_format_property`, `src/ui/gui_tests.rs::the_merge_bar_counts_conflicts_down_to_a_saved_result`, `src/ui/gui_tests.rs::a_merge_opened_in_the_window_keeps_its_base`, `src/ui/text_view.rs::resolving_one_of_two_equal_conflicts_leaves_the_other_open` | [three-way-merge](user-guide.adoc#three-way-merge) | The merge bar since 0.9.7. A result apart from the base by default from 0.9.13. |
| F017 | Drafts and finalized merges, *Verify*, *Export evidence...* | released | 0.9.13 | `src/core/merge_session.rs`, `src/ui/text_view.rs` | `src/core/merge_session.rs::only_a_finalized_result_still_as_written_succeeds`, `src/ui/text_view.rs::verify_checks_the_unsaved_result_and_the_evidence_hides_paths_when_asked`, `src/ui/text_view.rs::a_stale_base_the_result_overwrites_does_not_block_finalize`, `tests/cli.rs::git_keeps_a_draft_unresolved_and_takes_a_finished_merge`, `tests/cli.rs::mercurial_keeps_a_draft_unresolved_and_takes_a_finished_merge`, `tests/cli.rs::subversion_keeps_a_draft_unresolved_and_takes_a_finished_merge`, `tests/cli.rs::perforce_keeps_a_draft_unresolved_and_takes_a_finished_merge`, `src/ui/guide_workflow_tests.rs::a_draft_is_saved_and_a_changed_input_accepted_before_the_merge_is_finalized`, `src/core/merge_changes.rs::exactly_what_was_not_added_or_decided_is_missing`, `src/ui/gui_tests.rs::finalizing_a_merge_offers_to_add_what_is_missing` | [safe-merge](user-guide.adoc#safe-merge) | P4V does not read the exit code; three files without `-o`, and a conflict file, always exit with 0. |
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
| F026 | Image views, and *Line up moved rows* | released, changed in 0.9.13 | 0.9.0 | `src/core/image_cmp.rs`, `src/core/image_open.rs`, `src/core/image_save.rs`, `src/core/svg.rs`, `src/ui/image_view.rs`, `src/ui/image_view/tiles.rs` | `src/core/image_cmp.rs::lined_up_rows_leave_out_what_only_moved`, `src/ui/image_view.rs::an_image_longer_than_the_graphics_card_takes_is_drawn_in_every_mode`, `src/core/image_open.rs::images_are_read_as_the_decoder_converts_them`, `src/ui/image_view.rs::lined_up_rows_frame_each_image_in_its_place`, `src/ui/guide_workflow_tests.rs::moved_rows_are_lined_up_when_the_option_is_on`, `src/ui/format_tests.rs::each_image_format_is_saved_as_the_formats_page_says`, `src/core/image_save.rs::a_jpeg_file_keeps_its_quality_its_profile_and_its_rotation`, `tests/cli.rs::images_are_compared_by_their_pixels`, `src/ui/image_view.rs::svg_files_are_compared_as_drawings_and_not_changed`, `src/core/svg.rs::linked_pictures_are_read_from_the_folder_of_the_file_only`, `src/ui/gui_tests.rs::svg_files_are_compared_as_images_and_back_with_a_button`, `tests/cli.rs::svg_files_are_compared_as_text_or_as_drawings` | [image-comparison](user-guide.adoc#image-comparison), [svg-images](user-guide.adoc#svg-images) | *Line up moved rows* is new in 0.9.13: images of the same width, and not past about 11,000 rows. So are SVG files as images, on request and read-only; a drawing shows the fonts of the computer it is drawn on. Up to 0.9.12 a changed JPEG image could not be saved, and the command line did not compare pixels. First frame or page only. |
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
| F039 | Settings transfer (`.oxsettings`) | released | 0.9.13 | `src/settings_transfer.rs`, `src/ui/app.rs` | `src/settings_transfer.rs::portable_preferences_round_trip_without_history`, `src/settings_transfer.rs::older_import_backups_are_removed`, `src/ui/guide_workflow_tests.rs::exported_settings_are_imported_over_others_with_a_backup` | [settings-transfer](user-guide.adoc#settings-transfer) |  |
| F040 | Shareable change locations (`oxidemerge:v1:`) | released | 0.9.12 | `src/core/change_explorer.rs`, `src/ui/app.rs` | `src/core/change_explorer.rs::location_round_trips_and_rejects_absolute_paths`, `src/ui/gui_tests.rs::copy_change_location_and_goto_paste_selects_the_hunk` | [moving-between-differences](user-guide.adoc#moving-between-differences) |  |

## Review and analysis

| ID | Capability | Status | Since | Code | Tests | Described in | Limits |
|---|---|---|---|---|---|---|---|
| F041 | Merge verification of a text or folder merge | released | 0.9.6 | `src/core/merge_validation.rs`, `src/ui/merge_verification.rs` | `src/core/merge_validation.rs::plans_are_deterministic_and_validate_saved_bytes_not_only_lines`, `src/core/merge_validation.rs::folder_plan_verifies_retained_deleted_created_and_merged_outputs_and_source_drift` | [merge-verification](user-guide.adoc#merge-verification), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | Mechanical checks only: it never shows that a merge is correct. |
| F042 | Semantic comparison of JSON, XML, TOML and YAML | released | 0.9.6 | `src/core/semantic.rs`, `src/core/semantic/write.rs` | `src/core/semantic.rs::json_numbers_compare_by_value`, `src/ui/gui_tests.rs::semantic_three_way_shows_conflicts_and_takes_a_side_into_the_middle`, `src/core/folder.rs::structured_files_equal_by_structure_are_identical_only_when_asked`, `src/ui/guide_workflow_tests.rs::a_key_pairs_the_elements_of_an_array_in_the_semantic_view` | [semantic](user-guide.adoc#semantic), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | Without a key, an array item is marked moved only when the arrays hold the same items in another order. |
| F043 | Preview and merge non-conflicting semantic changes | released | 0.9.11 | `src/core/semantic/three_way.rs`, `src/ui/text_view.rs` | `src/core/semantic/three_way.rs::batch_combines_independent_edits_without_reapplying_or_overwriting`, `src/core/semantic/keyed.rs::keyed_arrays_take_additions_removals_and_a_new_order`, `src/core/semantic/three_way.rs::elements_that_were_moved_or_replaced_are_not_mixed_with_others` | [semantic](user-guide.adoc#semantic), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | Conflicts, ambiguous matches and values already edited are left out. Array elements are added, removed or moved only by a matching key (0.9.13). |
| F044 | Aligned Tree view of structured files | released | 0.9.8 | `src/core/semantic/xml_tree.rs`, `src/ui/xml_tree_view.rs` | `src/core/semantic/xml_tree.rs::search_finds_text_and_an_xpath_subset`, `src/core/semantic/xml_tree.rs::a_key_rule_pairs_reordered_books_with_one_change_and_one_move` | [tree](user-guide.adoc#tree), [analysis guide](analysis-guide.md#tree-view) | Automatic `id`, `name` or `key` pairing needs a unique value on every element. |
| F045 | Review workspace (`.oxmreview`) | released | 0.9.6 | `src/core/review_state.rs`, `src/core/review.rs` | `src/core/review_state.rs::stale_decisions_are_never_silently_reaccepted`, `src/core/review_state.rs::every_file_stands_in_one_place_and_changed_files_are_to_review_again` | [review-workspace](user-guide.adoc#review-workspace), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | The reviewer name is free text, not a verified identity. |
| F046 | Release summary and compare baselines | released, changed in 0.9.13 | 0.9.6 | `src/core/baseline.rs`, `src/ui/baseline_panel.rs` | `src/core/baseline.rs::renames_with_edits_are_suspected_only_on_a_clear_match_and_can_be_split`, `src/core/baseline.rs::a_review_snapshot_compares_with_a_folder`, `src/core/revisions.rs::a_depot_folder_is_a_release_baseline` | [baselines](user-guide.adoc#baselines), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | Renames with edits are only suspected. Subversion, Mercurial and Perforce sources from 0.9.13; Perforce is tested with a stand-in `p4`. |
| F047 | Potential impact, *exact* and *heuristic* | released | 0.9.6 | `src/core/impact.rs`, `src/core/impact/syntax.rs` | `src/core/impact.rs::imports_resolving_to_changed_files_are_exact_and_text_matches_heuristic`, `src/core/impact.rs::changed_functions_and_types_imported_by_name_are_exact_and_other_uses_heuristic` | [impact](user-guide.adoc#impact), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | *Exact* only where a file imports the changed definition by name; no types are resolved. |
| F083 | Firmware images, programs and linker maps by address, section and symbol (`--firmware`) | released | 0.9.13 | `src/core/firmware/mod.rs`, `src/core/firmware/records.rs`, `src/core/firmware/program.rs`, `src/core/firmware/pe.rs`, `src/core/firmware/macho.rs`, `src/core/firmware/map.rs`, `src/core/extract/elf.rs` | `tests/cli.rs::firmware_files_are_compared_by_address_section_and_symbol`, `tests/cli.rs::firmware_comparison_fails_safely_and_writes_only_its_report`, `src/core/firmware/tests.rs::elf_files_of_every_width_and_byte_order_are_read_alike`, `src/core/firmware/tests.rs::pe_programs_give_sections_imports_and_exports`, `src/core/firmware/tests.rs::mach_o_programs_are_compared_for_the_processor_chosen`, `src/core/firmware/tests.rs::damaged_programs_never_panic_or_hang` | [firmware-comparison](user-guide.adoc#firmware-comparison), [analysis guide](analysis-guide.md#firmware-and-programs) | Command line only. Machine code is not disassembled, and the signature of a PE file is not verified. |
| F084 | Semantic profiles: ignored paths, array keys and order, tolerances (`--semantic-profile`, `.oxrules`) | released | 0.9.13 | `src/core/semantic/profile.rs`, `src/core/decimal.rs`, `src/core/rules.rs` | `src/core/semantic/profile_tests.rs::ignored_paths_leave_out_what_is_below_them_and_are_listed`, `src/core/semantic/profile_tests.rs::arrays_follow_the_last_rule_for_their_path`, `tests/cli.rs::semantic_profiles_schemas_and_patches_work_from_the_command_line` | [semantic-profiles](user-guide.adoc#semantic-profiles), [analysis guide](analysis-guide.md#optional-analysis-policies-and-limits) | A subset of JSONPath and XPath, without filters. |
| F085 | JSON Schema checks of files and merge results (`--schema`) | released | 0.9.13 | `src/core/semantic/schema.rs`, `src/core/merge_session.rs` | `src/core/semantic/schema_tests.rs::what_cannot_be_evaluated_is_never_valid`, `src/core/semantic/schema_tests.rs::endless_and_deep_schemas_stop`, `src/core/merge_session.rs::a_required_schema_keeps_a_result_from_being_finalized` | [schema-check](user-guide.adoc#schema-check) | JSON, YAML and TOML only; no XSD; nothing is fetched; no `unevaluated*` or dynamic references; not run by the automatic merge of a folder. |
| F086 | JSON Patch and JSON Merge Patch of two JSON files (`--json-patch`, `--merge-patch`) | released | 0.9.13 | `src/core/semantic/patch.rs` | `src/core/semantic/patch.rs::random_documents_survive_the_round_trip`, `src/core/semantic/patch.rs::a_merge_patch_that_would_lose_a_null_is_refused` | [analysis-command-line](user-guide.adoc#analysis-command-line) | Written, not applied; a JSON Patch is not always the shortest. |
| F087 | Table profiles: tolerances, units, dates and names for each column, and the *Measurements* panel | released | 0.9.13 | `src/core/table_rules.rs`, `src/core/table_stats.rs`, `src/ui/text_view/measure.rs` | `src/ui/gui_tests.rs::table_measurements_are_judged_by_rules_that_a_profile_keeps`, `tests/cli.rs::tables_and_workbooks_compare_with_a_profile_from_the_command_line` | [table-profiles](user-guide.adoc#table-profiles), [analysis guide](analysis-guide.md#tables-and-workbooks) | Two files matched by key only. |
| F088 | Formulas, merged ranges and number formats of workbooks, and tables by record (`--table`) | released | 0.9.13 | `src/core/table_report.rs`, `src/core/table_join.rs`, `src/core/extract/workbook.rs`, `src/ui/text_view/measure.rs` | `src/core/table_report_tests.rs::formulas_are_compared_apart_from_their_results`, `src/core/table_join_tests.rs::tables_compared_in_parts_give_what_they_give_as_a_whole`, `src/core/table_report_tests.rs::records_without_a_key_are_lined_up`, `src/ui/gui_tests.rs::workbook_formulas_are_listed_and_lead_to_their_cells` | [table-reports](user-guide.adoc#table-reports), [analysis guide](analysis-guide.md#tables-and-workbooks) | Excel files; `.ods` files give values only. Formulas are not calculated. |
| F089 | Very large files compared in parts, read-only: text and binary (`--large-files`) | released | 0.9.13 | `src/core/large_file/mod.rs`, `src/core/large_file/text.rs`, `src/core/large_file/binary.rs`, `src/ui/large_view.rs`, `src/large_cli.rs` | `src/core/large_file/text_tests.rs::small_files_have_the_differences_of_the_normal_comparison`, `src/core/large_file/binary_tests.rs::differences_are_those_of_the_whole_comparison_wherever_parts_end`, `src/ui/gui_tests.rs::large_text_files_are_compared_in_parts_without_being_held` | [large-files](user-guide.adoc#large-files), [benchmarks](benchmarks.md#files-compared-in-parts) | Two files; no editing, merging or syntax highlighting. |
| F090 | Reports, patches and byte ranges of files compared in parts | released | 0.9.13 | `src/core/large_file/report.rs`, `src/core/large_file/binary.rs` | `src/core/large_file/report.rs::a_patch_makes_the_right_file_of_the_left_one`, `src/core/large_file/binary_tests.rs::an_exported_range_says_where_it_is_from`, `tests/cli.rs::files_compared_in_parts_give_the_same_answers` | [large-files](user-guide.adoc#large-files), [analysis guide](analysis-guide.md#files-compared-in-parts) | No patch for UTF-16 files or when options let different bytes count as equal. |
| F091 | Policy checks of folders, revisions and merges (`--check-policy`, *Check a policy...*, the job kind `check_policy`) | released | 0.9.13 | `src/core/policy/mod.rs`, `src/core/policy/check.rs`, `src/policy_cli.rs`, `src/ui/policy_panel.rs` | `src/core/policy/tests.rs::what_was_not_seen_never_passes`, `src/core/policy/tests.rs::a_policy_that_says_something_unknown_is_refused`, `tests/cli.rs::a_policy_check_has_exit_codes_of_its_own_and_changes_nothing`, `src/ui/gui_tests.rs::a_policy_is_checked_on_a_merge_before_it_is_saved` | [policies](user-guide.adoc#policies), [analysis guide](analysis-guide.md#policies) | Reviews are not signed. |
| F092 | Policy reports as JSON, Markdown, JUnit XML and HTML | released | 0.9.13 | `src/core/policy/report.rs` | `tests/cli.rs::policy_reports_match_the_saved_reference_reports`, `src/core/policy/tests.rs::policies_and_reports_meet_their_schemas`, `src/core/policy/tests.rs::hidden_names_and_values_are_in_no_report` | [policies](user-guide.adoc#policies), [analysis guide](analysis-guide.md#policies) | No SARIF. The CI examples were not run on the CI services. |
| F093 | Outline of every kind of comparison, with search and filters (*View → Outline*, Alt+O) | released | 0.9.13 | `src/core/outline.rs`, `src/ui/outline_panel.rs` | `src/ui/gui_tests/outline.rs::the_outline_and_the_comparison_select_the_same_difference`, `src/ui/gui_tests/outline.rs::programs_list_their_sections_and_symbols`, `src/ui/gui_tests/outline.rs::the_keyboard_alone_opens_walks_and_folds_the_outline`, `src/ui/gui_tests/outline.rs::a_very_long_outline_is_made_once_and_drawn_in_parts` | [outline](user-guide.adoc#outline) | At most 100,000 differences; web page comparisons have none. |
| F094 | Change inspector: what changed and why it counts (*View → Change inspector*, Alt+I; *Explain why different*) | released | 0.9.13 | `src/core/explain.rs`, `src/ui/outline_panel.rs` | `src/ui/gui_tests/outline.rs::the_context_menu_of_a_difference_tells_why_it_differs`, `src/ui/gui_tests/outline.rs::a_profile_changes_what_the_outline_lists`, `src/ui/gui_tests/outline.rs::each_kind_of_comparison_keeps_its_own_panels_and_a_workspace_keeps_them_all` | [outline](user-guide.adoc#outline) | Reasons are worked out for differences of up to 2,000 lines. |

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
| F054 | Git `difftool` and `mergetool` | released, changed in 0.9.13 | 0.9.2 | `src/main.rs`, `src/core/merge_session.rs` | `tests/cli.rs::git_keeps_a_draft_unresolved_and_takes_a_finished_merge`, `src/core/merge_session.rs::only_a_finalized_result_still_as_written_succeeds` | [git](user-guide.adoc#git), [safe-merge](user-guide.adoc#safe-merge) | 0.9.12 always exits with 0 from a merge Git starts. |
| F055 | Subversion `--diff-cmd` and `merge-tool-cmd` | released, changed in 0.9.13 | 0.9.8 | `src/core/vcs.rs`, `src/main.rs` | `tests/cli.rs::subversion_keeps_a_draft_unresolved_and_takes_a_finished_merge`, `tests/cli.rs::diff_style_labels_title_the_sides_and_descriptions_win_over_them`, `src/core/vcs.rs::external_merge_reads_subversion_and_perforce_orders` | [other-vcs](user-guide.adoc#other-vcs) |  |
| F056 | Mercurial `extdiff` and `merge-tools` | released, changed in 0.9.13 | 0.9.8 | `src/main.rs` | `tests/cli.rs::mercurial_keeps_a_draft_unresolved_and_takes_a_finished_merge` | [other-vcs](user-guide.adoc#other-vcs) |  |
| F057 | Perforce `P4DIFF`, `P4MERGE` and P4V | released, changed in 0.9.13, partial | 0.9.8 | `src/core/vcs.rs`, `src/core/merge_session.rs` | `tests/cli.rs::perforce_keeps_a_draft_unresolved_and_takes_a_finished_merge`, `src/core/vcs.rs::external_merge_reads_subversion_and_perforce_orders` | [other-vcs](user-guide.adoc#other-vcs) | The test with `p4 resolve` runs where `p4` and `p4d` are installed. P4V does not read the exit code. |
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
| F068 | `--merge-recover` | released | 0.9.13 | `src/main.rs`, `src/core/merge_journal.rs` | `tests/cli.rs::merge_recovery_with_nothing_to_undo_succeeds`, `src/core/merge_journal.rs::recovery_undoes_a_created_file_and_restores_a_replaced_one` | [scripting](user-guide.adoc#scripting), [operation-history](user-guide.adoc#operation-history) |  |
| F069 | Job files: `--job`, `--yes`, inputs and the JSON summary | released, changed in 0.9.13 | 0.9.8 | `src/main.rs`, `src/core/job.rs` | `tests/cli.rs::a_sync_job_changes_nothing_without_yes_and_stops_the_jobs_after_it`, `tests/cli.rs::jobs_go_on_after_a_failure_only_when_asked_and_large_deletions_need_leave` | [jobs](user-guide.adoc#jobs) | `${input:NAME}` since 0.9.12; `revisions` and `check_policy` from 0.9.13. |
| F070 | `--dry-run` | released | 0.9.12 | `src/main.rs`, `src/core/job.rs` | `src/core/job.rs::preview_lists_resolved_inputs_and_marks_when_yes_is_required` | [jobs](user-guide.adoc#jobs) |  |
| F071 | *Save as job...* and *Run job...* | released, changed in 0.9.13 | 0.9.8 | `src/ui/job_dialog.rs`, `src/ui/folder_view.rs`, `src/ui/app.rs` | `src/ui/job_dialog.rs::a_saved_compare_job_runs_and_writes_its_report_beside_the_job_file`, `src/ui/job_dialog.rs::a_job_writing_outside_its_folder_asks_and_runs_the_file_as_agreed`, `src/ui/folder_view.rs::a_job_names_no_temporary_copy_but_reads_a_working_folders_revision_again`, `src/ui/gui_tests.rs::a_job_of_two_revisions_keeps_the_commits_or_follows_the_branch` | [jobs-in-the-program](user-guide.adoc#jobs-in-the-program) | A folder compared with a revision, and two revisions, can be saved from 0.9.13; a web page or an archive cannot. |
| F082 | `oxidemerge.com`: PowerShell and the `cmd` prompt wait for OxideMerge on Windows | released | 0.9.13 | `launcher/src/main.rs`, `src/console.rs` | `launcher/tests/launcher.rs::the_exit_code_the_output_and_the_quotes_of_the_arguments_come_through`, `launcher/tests/launcher.rs::a_caller_that_takes_the_output_waits_for_the_window_to_close`, `launcher/src/main.rs::a_command_typed_at_the_cmd_prompt_is_told_from_one_in_a_batch_file` | [windows-shells](user-guide.adoc#windows-shells) | The tests in `launcher/tests` run on Windows only. `scripts/launcher-smoke.ps1` runs the release build from both shells. That the prompt comes back when a window opens, and that the window outlives the terminal, was checked by hand on Windows 11 Arm64. |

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
[feature comparison](OxideMerge_Feature_Comparison.md). The ratings are those of 0.9.14. A row rated
❌ is *not supported*; any other rests on at least one capability in the last release.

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
| Number of changes in each file, in the folder list; Percentage changed of each file and folder | F004 |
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
| List of a file's differences, with search | F093; in 0.9.12 the *Changes* tab of a text comparison (`src/core/change_explorer.rs`) |
| Explanation of a selected difference | F094 |
| Files larger than memory, compared in parts | F089, F090 |
| Tolerance for each table column; Statistics of the differences in a table column | F087 |
| Workbook formulas compared apart from results | F088 |
| PE and Mach-O program structure comparison; Firmware image comparison by address; Linker map comparison | F083 |
| Ignored paths, keys and tolerances by path | F084 |
| JSON Schema check | F085 |
| JSON Patch output | F086 |
| Policy check with exit codes for CI | F091, F092 |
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
  names every sample now, and `tests/cli.rs::samples_compare_as_their_readme_says` and
  `tests/cli.rs::samples_of_each_format_show_the_same_change` check the results.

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
- **I45.** A Perforce workspace set up with a `P4CONFIG` file was found only when OxideMerge was started
  inside it: `p4` takes its folder from the variable `PWD`, not from the folder that it is run in. Fixed
  in `src/core/perforce.rs`, and found with p4/p4d 2026.2 on macOS, where tests now start a server.
- **I46.** *Merge non-conflicting changes* could lose one element of a JSON, YAML or TOML list without a
  key and double another, when a side had moved the elements and one of its changes was a conflict, or when
  both sides had moved the same one to different places. XML was guarded against this for whole elements
  only. `src/core/semantic/three_way.rs` now guards every format, also when an element was moved and edited
  at once, or replaced with another one, and when values moved between two lists, also to a new one, from
  one that was removed, or into an element of another list. Three tests merge about
  5,900 random lists, also of records that have most of their values in common. In 9,000 random merges of
  records with named members, each member was the one that a merge of the members gives, or was left as it
  was where another change of the merge was a conflict.
- **I47.** What a compare of two revisions left out could change without a word: a link in a submodule, a
  Mercurial subrepository below the folder compared, or a file in Perforce with a `:` in its name. A
  Perforce path that ends with `/...` compared nothing, and a report could replace a compared file by
  another spelling of its name, or through a link. Fixed in `src/core/git.rs`, `src/core/vcs.rs` and
  `src/core/perforce.rs`, and tested with the real Git, Mercurial and Perforce on macOS.
- **I48.** Where file names ignore case, two files of a Mercurial or Subversion revision whose names differ
  only in case replaced each other, and a change in one was not seen. On macOS, Git writes the accents in
  names in its own way and then did not find a name that a repository has in the other way. Edited files in
  a submodule or subrepository did not count. Fixed in `src/core/git.rs` and `src/core/vcs.rs`, which
  compare the content of such files, as revision numbers and ids can differ for the same content and be
  the same for different files. Both kinds of names are tested on macOS only. A file in a Subversion
  external that cannot be read again by its path counts as different.
- **I49.** On Windows 11, a report could replace a file that both compared folders have when one folder was
  named through the share that Windows makes of a drive (`\\localhost\C$\…`). Fixed in `src/core/fsutil.rs`
  and the places that check where a report goes; the test
  `tests/cli.rs::every_spelling_of_a_windows_path_is_compared_and_kept` runs on Windows only.
- **I50.** The pictures taken on Windows showed the side panel wider than the guides say: long paths in the
  baselines and a row of buttons in *Merge verification* set its width, and the comparison beside it was left
  with cut names, or with headings that ran into each other. The rows take more lines now, and the panel lies
  over the comparison sooner. `src/ui/gui_tests.rs` measures it for both kinds of merge and for the
  baselines in all 11 languages (`the_baselines_panel_leaves_the_folder_list_its_room_in_every_language`
  and the two before it).
- **I51.** With a Perforce workspace path, *Compare two revisions* named a link to a folder after the folder it
  leads to, and then left out the files under that name. Found with p4/p4d 2026.2 on macOS by a test that
  compares random changelists with only the changed files and with all of them. Fixed in
  `src/core/perforce.rs`.
- **I52.** A folder merge that did not finish, and that could not be undone in full, was missing from
  *Operation History* for a moment, or counted as still running, when another program was being started just
  then: that program held a copy of the journal's lock. Found on Linux by a test that failed now and then.
  Fixed in `src/core/merge_journal.rs` with the lock that `src/core/folder_sync.rs` has for its journals
  (`Locked` in `src/core/fsutil.rs`); the test is
  `src/core/merge_journal.rs::a_journal_let_go_of_is_free_while_a_program_starts`.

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
