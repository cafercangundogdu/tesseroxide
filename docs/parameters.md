# Tesseract parameters in tesseroxide

Tesseract 5.5.4 has 633 parameters. tesseroxide accepts all of them: as `-c name=value` and in config files on
the command line, through `TessBaseAPISetVariable` and `TessBaseAPIReadConfigFile` in the C library, and in the
`config` argument of the Python functions. The values are stored, and `--print-parameters` lists them. Not all of
them have an effect:

| status | parameters | meaning |
|---|---|---|
| [Applied](#applied) | 77 | has the effect it has in Tesseract; see also [Differences found](#differences-found) |
| [Not implemented](#not-implemented) | 178 | no effect, although Tesseract uses it outside the legacy engine, mostly in the page layout |
| [Refused](#refused) | 5 | the command line stops with an error (training modes, UNLV output) |
| [Legacy engine](#legacy-engine) | 260 | no effect; Tesseract uses it in the legacy engine, for training or for UNLV output only, or not at all |
| [Debugging](#debugging) | 113 | no effect; in Tesseract it prints messages, opens windows or writes debug files |

When a parameter that is not implemented is set to another value than its default, the command line says so on
stderr and continues:

```
Warning: The parameter 'textord_heavy_nr' is not implemented in tesseroxide and has no effect.
```

It does not say so for values from the language config inside a `.traineddata` file, nor for the settings in
Tesseract's own config files (`kannada`, `get.images` and the training configs contain such parameters). The
libraries do not warn. In Rust, `tesseroxide::params::find("name")` returns the definition of a parameter, and its
`support()` the status.

## Applied

Line recognition, dictionaries, choice of the language (22):

`classify_max_certainty_margin`, `classify_max_rating_ratio`, `invert_threshold`, `lstm_choice_iterations`,
`lstm_choice_mode`, `lstm_rating_coefficient`, `lstm_use_matrix`, `preserve_interword_spaces`,
`stopper_certainty_per_char`, `stopper_no_acceptable_choices`, `stopper_nondict_certainty_base`,
`stopper_smallword_size`, `tessedit_char_blacklist`, `tessedit_char_unblacklist`, `tessedit_char_whitelist`,
`tessedit_do_invert`, `tessedit_load_sublangs`, `tessedit_write_params_to_file`, `user_patterns_file`,
`user_patterns_suffix`, `user_words_file`, `user_words_suffix`

Page layout, binarization, orientation and script detection (36):

`edges_children_count_limit`, `edges_children_fix`, `edges_max_children_layers`,
`edges_max_children_per_outline`, `edges_use_new_outline_complexity`, `min_characters_to_try`,
`min_orientation_margin`, `ocr_devanagari_split_strategy`, `pageseg_devanagari_split_strategy`,
`tessedit_pageseg_mode`, `textord_force_make_prop_words`, `textord_max_noise_size`, `textord_no_rejects`,
`textord_noise_normratio`, `textord_noise_rejwords`, `textord_noise_sizelimit`, `textord_noise_syfract`,
`textord_single_height_mode`, `textord_tabfind_aligned_gap_fraction`, `textord_tabfind_vertical_text_ratio`,
`textord_tabvector_vertical_box_ratio`, `textord_tabvector_vertical_gap_fraction`, `textord_use_cjk_fp_model`,
`thresholding_kfactor`, `thresholding_method`, `thresholding_score_fraction`, `thresholding_smooth_kernel_size`,
`thresholding_tile_size`, `thresholding_window_size`, `tosp_force_wordbreak_on_punct`,
`tosp_old_sp_kn_th_factor`, `tosp_old_to_constrain_sp_kn`, `tosp_old_to_method`,
`tosp_only_small_gaps_for_kern`, `tosp_use_pre_chopping`, `user_defined_dpi`

Output files (17):

`document_title`, `hocr_char_boxes`, `hocr_font_info`, `jpg_quality`, `page_separator`, `page_xml_level`,
`page_xml_polygon`, `tessedit_create_alto`, `tessedit_create_boxfile`, `tessedit_create_hocr`,
`tessedit_create_lstmbox`, `tessedit_create_page_xml`, `tessedit_create_pdf`, `tessedit_create_tsv`,
`tessedit_create_txt`, `tessedit_create_wordstrbox`, `textonly_pdf`

Input pages and messages (2):

`debug_file`, `tessedit_page_number`

### Differences found

In the [comparison](#how-the-lists-were-made) these parameters gave the same result as in Tesseract, except for:

- `thresholding_method` other than 0, 1 and 2: Tesseract then uses the Leptonica Otsu method (1), tesseroxide
  Tesseract's own (0).
- `thresholding_method` 2 with `--psm 0` on images that state a resolution: Tesseract does not pass it on and works
  with 70 dpi, tesseroxide uses it. The result differed on 18 of 34 such images.
- `user_defined_dpi` (also set by `--dpi`) outside 70–2400: Tesseract prints a warning and continues with the nearer
  limit, tesseroxide prints nothing and does not correct the value, so the result can differ.
- `textord_noise_sizelimit` above 1 (the default is 0.5): other boxes in TSV and hOCR, with 1.25 on 4 of 30 images,
  with 2 on 10 of 14. The text was the same.
- `ocr_devanagari_split_strategy` 1 and 2: other boxes on 5 of 30 images (recognized with the `eng` model), other text
  on 4 of them.
- `--psm 0` (orientation and script detection alone) uses the default values of the `edges_*` and `textord_*`
  parameters. In Tesseract `edges_children_count_limit` 1 changed the result on 3 of 12 images and
  `textord_max_noise_size` 18 on 6.
- `--psm 0` together with `-c tessedit_pageseg_mode=N`: Tesseract ignores N, tesseroxide stops with an error unless N
  is 0 or 6.
- `min_characters_to_try` and `min_orientation_margin` when `osd` stands next to another language (`-l eng+osd
  --psm 1`): the detection itself gives other scores than in Tesseract then, so these limits can decide differently.
- `tessedit_write_params_to_file` writes the parameters in the order of `--print-parameters`, see below.

Five parameters changed nothing in either program: `edges_children_fix`, `stopper_certainty_per_char`,
`stopper_smallword_size`, `textord_tabvector_vertical_box_ratio` and `textord_tabvector_vertical_gap_fraction`.

## Not implemented

Changing these changed Tesseract's result in the comparison (132):

`dotproduct`, `edges_boxarea`, `edges_childarea`, `edges_children_per_grandchild`, `edges_min_nonhole`,
`enable_noise_removal`, `gapmap_big_gaps`, `gapmap_use_ends`, `oldbl_corrfix`, `oldbl_dot_error_size`,
`oldbl_holed_losscount`, `oldbl_xhfract`, `pageseg_apply_music_mask`, `paragraph_text_based`,
`pitsync_joined_edge`, `pitsync_linear_version`, `stream_filelist`, `tessedit_init_config_only`,
`tessedit_ocr_engine_mode`, `tessedit_resegment_from_line_boxes`, `tessedit_train_from_boxes`,
`tessedit_write_images`, `textord_all_prop`, `textord_ascheight_mode_fraction`, `textord_ascx_ratio_max`,
`textord_ascx_ratio_min`, `textord_balance_factor`, `textord_biased_skewcalc`, `textord_blshift_maxshift`,
`textord_blshift_xfraction`, `textord_chop_width`, `textord_chopper_test`, `textord_descheight_mode_fraction`,
`textord_descx_ratio_max`, `textord_descx_ratio_min`, `textord_disable_pitch_test`, `textord_equation_detect`,
`textord_excess_blobsize`, `textord_expansion_factor`, `textord_fast_pitch_test`, `textord_fix_makerow_bug`,
`textord_fix_xheight_bug`, `textord_fp_chop_error`, `textord_heavy_nr`, `textord_initialasc_ile`,
`textord_initialx_ile`, `textord_interpolating_skew`, `textord_linespace_iqrlimit`, `textord_max_blob_overlaps`,
`textord_min_blob_height_fraction`, `textord_min_blobs_in_row`, `textord_min_linesize`, `textord_min_xheight`,
`textord_minxh`, `textord_new_initial_xheight`, `textord_noise_area_ratio`, `textord_noise_hfract`,
`textord_noise_rejrows`, `textord_noise_sizefraction`, `textord_noise_sncount`, `textord_noise_sxfract`,
`textord_noise_translimit`, `textord_occupancy_threshold`, `textord_ocropus_mode`, `textord_old_baselines`,
`textord_old_xheight`, `textord_oldbl_jumplimit`, `textord_oldbl_merge_parts`, `textord_oldbl_paradef`,
`textord_oldbl_split_splines`, `textord_overlap_x`, `textord_parallel_baselines`, `textord_pitch_scalebigwords`,
`textord_projection_scale`, `textord_really_old_xheight`, `textord_restore_underlines`, `textord_skew_ile`,
`textord_skewsmooth_offset`, `textord_skewsmooth_offset2`, `textord_space_size_is_variable`,
`textord_spacesize_ratioprop`, `textord_spline_medianwin`, `textord_tabfind_find_tables`,
`textord_tabfind_force_vertical_text`, `textord_tabfind_vertical_text`, `textord_tablefind_recognize_tables`,
`textord_underline_offset`, `textord_underline_threshold`, `textord_underline_width`, `textord_width_limit`,
`textord_words_def_fixed`, `textord_words_def_prop`, `textord_words_pitchsd_threshold`,
`textord_xheight_error_margin`, `textord_xheight_mode_fraction`, `tosp_all_flips_fuzzy`,
`tosp_dont_fool_with_small_kerns`, `tosp_enough_space_samples_for_median`, `tosp_fuzzy_kn_fraction`,
`tosp_fuzzy_space_factor2`, `tosp_gap_factor`, `tosp_ignore_big_gaps`, `tosp_ignore_very_big_gaps`,
`tosp_improve_thresh`, `tosp_init_guess_kn_mult`, `tosp_init_guess_xht_mult`, `tosp_kern_gap_factor1`,
`tosp_kern_gap_factor2`, `tosp_kern_gap_factor3`, `tosp_large_kerning`, `tosp_max_sane_kn_thresh`,
`tosp_min_sane_kn_sp`, `tosp_narrow_aspect_ratio`, `tosp_narrow_blobs_not_cert`, `tosp_narrow_fraction`,
`tosp_near_lh_edge`, `tosp_only_use_xht_gaps`, `tosp_pass_wide_fuzz_sp_to_context`, `tosp_redo_kern_limit`,
`tosp_row_use_cert_spaces`, `tosp_sanity_method`, `tosp_silly_kn_sp_gap`, `tosp_stats_use_xht_gaps`,
`tosp_table_kn_sp_ratio`, `tosp_table_xht_sp_ratio`, `tosp_threshold_bias1`, `tosp_threshold_bias2`,
`tosp_use_xht_gaps`, `tosp_wide_aspect_ratio`, `tosp_wide_fraction`, `words_default_fixed_limit`,
`words_default_fixed_space`

Changing these did not, although Tesseract's code uses them, some only together with another parameter (46):

`curl_cookiefile`, `curl_timeout`, `edges_patharea_ratio`, `gapmap_no_isolated_quanta`, `oldbl_xhfix`,
`textord_blockndoc_fixed`, `textord_blocksall_fixed`, `textord_blocksall_prop`, `textord_dotmatrix_gap`,
`textord_fpiqr_ratio`, `textord_lms_line_trials`, `textord_max_pitch_iqr`, `textord_pitch_range`,
`textord_pitch_rowsimilarity`, `textord_skew_lag`, `textord_spline_minblobs`, `textord_spline_shift_fraction`,
`textord_straight_baselines`, `textord_words_default_maxspace`, `textord_words_default_minspace`,
`textord_words_default_nonspace`, `textord_words_maxspace`, `textord_words_min_minspace`,
`textord_words_veto_power`, `textord_wordstats_smooth_factor`, `tosp_block_use_cert_spaces`,
`tosp_enough_small_gaps`, `tosp_few_samples`, `tosp_flip_caution`, `tosp_flip_fuzz_kn_to_sp`,
`tosp_flip_fuzz_sp_to_kn`, `tosp_fuzzy_limit_all`, `tosp_fuzzy_sp_fraction`, `tosp_fuzzy_space_factor`,
`tosp_fuzzy_space_factor1`, `tosp_old_to_bug_fix`, `tosp_only_use_prop_rows`,
`tosp_recovery_isolated_row_stats`, `tosp_rep_space`, `tosp_row_use_cert_spaces1`, `tosp_rule_9_test_punct`,
`tosp_short_row`, `tosp_table_fuzzy_kn_sp_ratio`, `words_default_prop_nonspace`, `words_initial_lower`,
`words_initial_upper`

Some of them are not about the page layout:

- `tessedit_write_images`: Tesseract writes the binarized page to `<outputbase>.processed.tif`.
- `tessedit_ocr_engine_mode`: tesseroxide always uses the LSTM engine, which is what the value 1 asks for, so there is
  no warning for 1. `--oem 0` and `--oem 2` print a warning of their own.
- `dotproduct` selects a SIMD function in Tesseract. tesseroxide checks the value, but always selects its kernels
  itself (`TESSEROXIDE_ISA`).
- `stream_filelist`: Tesseract then reads the names of the images from stdin, whatever `imagename` is. A list given on
  stdin with `stdin` as `imagename` works in both programs.
- `curl_timeout`, `curl_cookiefile`: for images given as URL, which tesseroxide does not download.
- `tessedit_init_config_only`, `tessedit_resegment_from_line_boxes`, `tessedit_train_from_boxes`: used by the training
  configs.

`tessedit_init_config_only`, `tessedit_train_from_boxes`, `textord_equation_detect` and `textord_spacesize_ratioprop`
(set to 0) are in the first list because Tesseract crashed.

## Refused

When one of these is switched on, the command line ends with exit code 1; the libraries ignore them:

`tessedit_ambigs_training`, `tessedit_make_boxes_from_boxes`, `tessedit_resegment_from_boxes`,
`tessedit_train_line_recognizer`, `tessedit_write_unlv`

## Legacy engine

tesseroxide has no legacy engine, so these have no effect:

`allow_blob_division`, `applybox_exposure_pattern`, `applybox_learn_chars_and_char_frags_mode`,
`applybox_learn_ngrams_mode`, `applybox_page`, `assume_fixed_pitch_char_segment`, `bland_unrej`,
`certainty_scale`, `chop_center_knob`, `chop_centered_maxwidth`, `chop_enable`, `chop_good_split`,
`chop_inside_angle`, `chop_max_seam_evals`, `chop_max_seam_evals_pass`, `chop_min_outline_area`,
`chop_min_outline_points`, `chop_new_seam_pile`, `chop_ok_split`, `chop_overlap_knob`, `chop_same_distance`,
`chop_seam_pile_size`, `chop_sharpness_knob`, `chop_split_dist_knob`, `chop_split_length`,
`chop_vertical_creep`, `chop_width_change_knob`, `chop_x_y_weight`, `chs_leading_punct`, `chs_trailing_punct1`,
`chs_trailing_punct2`, `classify_adapt_feature_threshold`, `classify_adapt_proto_threshold`,
`classify_adapted_pruning_factor`, `classify_adapted_pruning_threshold`, `classify_bln_numeric_mode`,
`classify_char_norm_range`, `classify_character_fragments_garbage_certainty_threshold`,
`classify_class_pruner_multiplier`, `classify_class_pruner_threshold`, `classify_cp_angle_pad_loose`,
`classify_cp_angle_pad_medium`, `classify_cp_angle_pad_tight`, `classify_cp_cutoff_strength`,
`classify_cp_end_pad_loose`, `classify_cp_end_pad_medium`, `classify_cp_end_pad_tight`,
`classify_cp_side_pad_loose`, `classify_cp_side_pad_medium`, `classify_cp_side_pad_tight`,
`classify_enable_adaptive_matcher`, `classify_enable_learning`, `classify_font_name`,
`classify_integer_matcher_multiplier`, `classify_max_slope`, `classify_min_slope`,
`classify_misfit_junk_penalty`, `classify_nonlinear_norm`, `classify_norm_adj_curl`,
`classify_norm_adj_midpoint`, `classify_norm_method`, `classify_num_cp_levels`, `classify_pico_feature_length`,
`classify_pp_angle_pad`, `classify_pp_end_pad`, `classify_pp_side_pad`, `classify_save_adapted_templates`,
`classify_use_pre_adapted_templates`, `conflict_set_I_l_1`, `crunch_accept_ok`, `crunch_del_cert`,
`crunch_del_high_word`, `crunch_del_low_word`, `crunch_del_max_ht`, `crunch_del_min_ht`, `crunch_del_min_width`,
`crunch_del_rating`, `crunch_early_convert_bad_unlv_chs`, `crunch_early_merge_tess_fails`,
`crunch_include_numerals`, `crunch_leave_accept_strings`, `crunch_leave_lc_strings`, `crunch_leave_ok_strings`,
`crunch_leave_uc_strings`, `crunch_long_repetitions`, `crunch_poor_garbage_cert`, `crunch_poor_garbage_rate`,
`crunch_pot_indicators`, `crunch_pot_poor_cert`, `crunch_pot_poor_rate`, `crunch_rating_max`,
`crunch_small_outlines_size`, `crunch_terrible_garbage`, `crunch_terrible_rating`,
`disable_character_fragments`, `doc_dict_certainty_threshold`, `doc_dict_pending_threshold`, `file_type`,
`fixsp_done_mode`, `fixsp_non_noise_limit`, `fixsp_small_outlines_size`, `force_word_assoc`,
`language_model_min_compound_length`, `language_model_ngram_nonmatch_score`, `language_model_ngram_on`,
`language_model_ngram_order`, `language_model_ngram_rating_factor`, `language_model_ngram_scale_factor`,
`language_model_ngram_small_prob`, `language_model_ngram_space_delimited_language`,
`language_model_ngram_use_only_first_uft8_step`, `language_model_penalty_case`,
`language_model_penalty_chartype`, `language_model_penalty_font`, `language_model_penalty_increment`,
`language_model_penalty_non_dict_word`, `language_model_penalty_non_freq_dict_word`,
`language_model_penalty_punc`, `language_model_penalty_script`, `language_model_penalty_spacing`,
`language_model_use_sigmoidal_certainty`, `language_model_viterbi_list_max_num_prunable`,
`language_model_viterbi_list_max_size`, `load_bigram_dawg`, `load_freq_dawg`, `load_number_dawg`,
`load_punc_dawg`, `load_system_dawg`, `load_unambig_dawg`, `matcher_avg_noise_size`, `matcher_bad_match_pad`,
`matcher_clustering_max_angle_delta`, `matcher_good_threshold`, `matcher_min_examples_for_prototyping`,
`matcher_perfect_threshold`, `matcher_permanent_classes_min`, `matcher_rating_margin`,
`matcher_reliable_adaptive_result`, `matcher_sufficient_examples_for_prototyping`, `max_permuter_attempts`,
`merge_fragments_in_matrix`, `min_sane_x_ht_pixels`, `noise_cert_basechar`, `noise_cert_disjoint`,
`noise_cert_factor`, `noise_cert_punc`, `noise_maxperblob`, `noise_maxperword`, `numeric_punctuation`,
`ok_repeated_ch_non_alphanum_wds`, `outlines_2`, `outlines_odd`, `output_ambig_words_file`,
`pitsync_offset_freecut_fraction`, `poly_allow_detailed_fx`, `poly_wide_objects_better`, `prioritize_division`,
`quality_blob_pc`, `quality_char_pc`, `quality_min_initial_alphas_reqd`, `quality_outline_pc`, `quality_rej_pc`,
`quality_rowrej_pc`, `rating_scale`, `rej_1Il_trust_permuter_type`, `rej_1Il_use_dict_word`,
`rej_alphas_in_number_perm`, `rej_trust_doc_dawg`, `rej_use_good_perm`, `rej_use_sensible_wd`,
`rej_use_tess_accepted`, `rej_use_tess_blanks`, `rej_whole_of_mostly_reject_word_fract`,
`repair_unchopped_blobs`, `save_alt_choices`, `save_doc_words`, `segment_nonalphabetic_script`,
`segment_penalty_dict_case_bad`, `segment_penalty_dict_case_ok`, `segment_penalty_dict_frequent_word`,
`segment_penalty_dict_nonword`, `segment_penalty_garbage`, `segsearch_max_char_wh_ratio`,
`segsearch_max_futile_classifications`, `segsearch_max_pain_points`, `speckle_large_max_size`,
`speckle_rating_penalty`, `stopper_allowable_character_badness`, `stopper_phase2_certainty_rejection_offset`,
`subscript_max_y_top`, `superscript_bettered_certainty`, `superscript_min_y_bottom`,
`superscript_scaledown_ratio`, `superscript_worse_certainty`, `suspect_accept_rating`, `suspect_constrain_1Il`,
`suspect_level`, `suspect_rating_per_ch`, `suspect_short_words`, `tess_bn_matching`, `tess_cn_matching`,
`tessedit_certainty_threshold`, `tessedit_class_miss_scale`, `tessedit_dont_blkrej_good_wds`,
`tessedit_dont_rowrej_good_wds`, `tessedit_enable_bigram_correction`, `tessedit_enable_dict_correction`,
`tessedit_enable_doc_dict`, `tessedit_fix_fuzzy_spaces`, `tessedit_fix_hyphens`, `tessedit_flip_0O`,
`tessedit_font_id`, `tessedit_good_doc_still_rowrej_wd`, `tessedit_good_quality_unrej`, `tessedit_image_border`,
`tessedit_lower_flip_hyphen`, `tessedit_minimal_rej_pass1`, `tessedit_minimal_rejection`,
`tessedit_override_permuter`, `tessedit_parallelize`, `tessedit_prefer_joined_punct`,
`tessedit_preserve_blk_rej_perfect_wds`, `tessedit_preserve_min_wd_len`,
`tessedit_preserve_row_rej_perfect_wds`, `tessedit_reject_bad_qual_wds`, `tessedit_reject_block_percent`,
`tessedit_reject_doc_percent`, `tessedit_reject_mode`, `tessedit_reject_row_percent`,
`tessedit_row_rej_good_docs`, `tessedit_tess_adaption_mode`, `tessedit_test_adaption`,
`tessedit_truncate_wordchoice_log`, `tessedit_unrej_any_wd`, `tessedit_upper_flip_hyphen`,
`tessedit_use_primary_params_model`, `tessedit_use_reject_spaces`, `tessedit_whole_wd_rej_row_percent`,
`tessedit_word_for_word`, `tessedit_write_block_separators`, `tessedit_write_rep_codes`,
`tessedit_zero_kelvin_rejection`, `tessedit_zero_rejection`, `textord_noise_rowratio`,
`textord_words_definite_spread`, `textord_words_initial_lower`, `textord_words_initial_upper`,
`textord_words_minlarge`, `unlv_tilde_crunching`, `unrecognised_char`, `use_ambigs_for_adaption`,
`use_only_first_uft8_step`, `wordrec_enable_assoc`, `wordrec_max_join_chunks`, `wordrec_run_blamer`,
`wordrec_skip_no_truth_words`, `x_ht_acceptance_tolerance`, `x_ht_min_change`, `xheight_penalty_inconsistent`,
`xheight_penalty_subscripts`

They do not change what Tesseract's LSTM engine recognizes either. Two things do change in Tesseract:

- Orientation and script detection uses the classifier of the legacy engine. With `-l osd --psm 0`, 13 of the
  parameters changed its result: `certainty_scale`, `classify_bln_numeric_mode`, `classify_class_pruner_multiplier`,
  `classify_class_pruner_threshold`, `classify_cp_cutoff_strength`, `classify_integer_matcher_multiplier`,
  `classify_nonlinear_norm`, `classify_norm_adj_curl`, `classify_norm_adj_midpoint`, `disable_character_fragments`,
  `poly_allow_detailed_fx`, `poly_wide_objects_better`, `tessedit_class_miss_scale`. tesseroxide detects the
  orientation and the script with the default values.
- `classify_save_adapted_templates` makes Tesseract write the legacy engine's templates to `<outputbase>.a`, also when
  it recognizes with LSTM.

## Debugging

`ambigs_debug_level`, `applybox_debug`, `bidi_debug`, `chop_debug`, `classify_debug_character_fragments`,
`classify_debug_level`, `classify_enable_adaptive_debugger`, `classify_learn_debug_str`,
`classify_learning_debug_level`, `crunch_debug`, `dawg_debug_level`, `debug_fix_space_level`,
`debug_noise_removal`, `debug_x_ht_level`, `devanagari_split_debugimage`, `devanagari_split_debuglevel`,
`edges_debug`, `editor_image_blob_bb_color`, `editor_image_menuheight`, `editor_image_win_name`,
`editor_image_word_bb_color`, `editor_image_xpos`, `editor_image_ypos`, `editor_word_height`,
`editor_word_name`, `editor_word_width`, `editor_word_xpos`, `editor_word_ypos`, `equationdetect_save_bi_image`,
`equationdetect_save_merged_image`, `equationdetect_save_seed_image`, `equationdetect_save_spt_image`,
`gapmap_debug`, `hyphen_debug_level`, `interactive_display_mode`, `language_model_debug_level`, `log_level`,
`matcher_debug_flags`, `matcher_debug_level`, `matcher_debug_separate_windows`, `multilang_debug_level`,
`paragraph_debug_level`, `poly_debug`, `segsearch_debug_level`, `stopper_debug_level`, `superscript_debug`,
`tessedit_adaption_debug`, `tessedit_bigram_debug`, `tessedit_debug_block_rejection`,
`tessedit_debug_doc_rejection`, `tessedit_debug_fonts`, `tessedit_debug_quality_metrics`,
`tessedit_display_outwords`, `tessedit_dump_choices`, `tessedit_dump_pageseg_images`,
`tessedit_rejection_debug`, `tessedit_timing_debug`, `test_pt`, `test_pt_x`, `test_pt_y`,
`textord_baseline_debug`, `textord_debug_baselines`, `textord_debug_blob`, `textord_debug_block`,
`textord_debug_bugs`, `textord_debug_pitch_metric`, `textord_debug_pitch_test`, `textord_debug_printable`,
`textord_debug_tabfind`, `textord_debug_xheights`, `textord_noise_debug`, `textord_oldbl_debug`,
`textord_show_blobs`, `textord_show_boxes`, `textord_show_expanded_rows`, `textord_show_final_blobs`,
`textord_show_final_rows`, `textord_show_fixed_cuts`, `textord_show_initial_rows`, `textord_show_initial_words`,
`textord_show_page_cuts`, `textord_show_parallel_rows`, `textord_show_row_cuts`, `textord_show_tables`,
`textord_tabfind_only_strokewidths`, `textord_tabfind_show_blocks`, `textord_tabfind_show_columns`,
`textord_tabfind_show_finaltabs`, `textord_tabfind_show_images`, `textord_tabfind_show_initial_partitions`,
`textord_tabfind_show_initialtabs`, `textord_tabfind_show_partitions`, `textord_tabfind_show_reject_blobs`,
`textord_tabfind_show_strokewidths`, `textord_tabfind_show_vlines`, `textord_tablefind_show_mark`,
`textord_tablefind_show_stats`, `textord_test_landscape`, `textord_test_x`, `textord_test_y`,
`textord_testregion_bottom`, `textord_testregion_left`, `textord_testregion_right`, `textord_testregion_top`,
`thresholding_debug`, `tosp_debug_level`, `word_to_debug`, `wordrec_blob_pause`, `wordrec_debug_blamer`,
`wordrec_debug_level`, `wordrec_display_all_blobs`, `wordrec_display_segmentations`, `wordrec_display_splits`

With `interactive_display_mode` Tesseract opens a window instead of writing the result. None of the others that were
tried (90) changed its text, TSV or hOCR.

## How the lists were made

In the code: a parameter counts as applied when tesseroxide's code uses its value for the result; a unit test compares
the lists with the code. For the others the uses in the source code of Tesseract 5.5.4 were looked up, and a Tesseract
that logs every access to a parameter showed which ones it reads when it recognizes with LSTM.

By comparison (2026-12-12): Tesseract 5.5.4 with Leptonica 1.87, built with GCC 13 on Linux x86-64, and tesseroxide
recognized the same images with the `tessdata_fast` models `eng`, `tur` and `osd` (a few also with `tessdata_best`), each
time with one parameter changed; where a parameter only matters together with another one, that one was changed too.
About 84,000 runs on 204 images compared text, TSV, hOCR, PAGE XML and all other files written, stdout and the exit
code. Every parameter without `debug` or `display` in its name was set to one or two other values on 20 pages with
PSM 3; those that Tesseract reads with LSTM also with PSM 0, 1, 4–8 and 10–13, with two languages and with extreme
values. The debugging parameters were changed in Tesseract on 6 images, except the 22 that only exist in a build with
graphics support.

"No change" therefore means: not on these images with these values.

`--print-parameters` prints the parameters of a Tesseract built with graphics support, in the order of Homebrew's build;
other builds use another order, and one without graphics support leaves out the 22.
