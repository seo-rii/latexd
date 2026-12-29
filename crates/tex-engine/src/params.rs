//! Read access to the parameters stored in the table of equivalents.
#![allow(dead_code)]

use crate::constants::*;
use crate::state::Engine;

impl Engine {
    #[inline]
    pub fn pretolerance(&self) -> i32 {
        self.int_par(PRETOLERANCE_CODE)
    }
    #[inline]
    pub fn tolerance(&self) -> i32 {
        self.int_par(TOLERANCE_CODE)
    }
    #[inline]
    pub fn line_penalty(&self) -> i32 {
        self.int_par(LINE_PENALTY_CODE)
    }
    #[inline]
    pub fn hyphen_penalty(&self) -> i32 {
        self.int_par(HYPHEN_PENALTY_CODE)
    }
    #[inline]
    pub fn ex_hyphen_penalty(&self) -> i32 {
        self.int_par(EX_HYPHEN_PENALTY_CODE)
    }
    #[inline]
    pub fn club_penalty(&self) -> i32 {
        self.int_par(CLUB_PENALTY_CODE)
    }
    #[inline]
    pub fn widow_penalty(&self) -> i32 {
        self.int_par(WIDOW_PENALTY_CODE)
    }
    #[inline]
    pub fn display_widow_penalty(&self) -> i32 {
        self.int_par(DISPLAY_WIDOW_PENALTY_CODE)
    }
    #[inline]
    pub fn broken_penalty(&self) -> i32 {
        self.int_par(BROKEN_PENALTY_CODE)
    }
    #[inline]
    pub fn bin_op_penalty(&self) -> i32 {
        self.int_par(BIN_OP_PENALTY_CODE)
    }
    #[inline]
    pub fn rel_penalty(&self) -> i32 {
        self.int_par(REL_PENALTY_CODE)
    }
    #[inline]
    pub fn pre_display_penalty(&self) -> i32 {
        self.int_par(PRE_DISPLAY_PENALTY_CODE)
    }
    #[inline]
    pub fn post_display_penalty(&self) -> i32 {
        self.int_par(POST_DISPLAY_PENALTY_CODE)
    }
    #[inline]
    pub fn inter_line_penalty(&self) -> i32 {
        self.int_par(INTER_LINE_PENALTY_CODE)
    }
    #[inline]
    pub fn double_hyphen_demerits(&self) -> i32 {
        self.int_par(DOUBLE_HYPHEN_DEMERITS_CODE)
    }
    #[inline]
    pub fn final_hyphen_demerits(&self) -> i32 {
        self.int_par(FINAL_HYPHEN_DEMERITS_CODE)
    }
    #[inline]
    pub fn adj_demerits(&self) -> i32 {
        self.int_par(ADJ_DEMERITS_CODE)
    }
    #[inline]
    pub fn mag(&self) -> i32 {
        self.int_par(MAG_CODE)
    }
    #[inline]
    pub fn delimiter_factor(&self) -> i32 {
        self.int_par(DELIMITER_FACTOR_CODE)
    }
    #[inline]
    pub fn looseness(&self) -> i32 {
        self.int_par(LOOSENESS_CODE)
    }
    #[inline]
    pub fn time(&self) -> i32 {
        self.int_par(TIME_CODE)
    }
    #[inline]
    pub fn day(&self) -> i32 {
        self.int_par(DAY_CODE)
    }
    #[inline]
    pub fn month(&self) -> i32 {
        self.int_par(MONTH_CODE)
    }
    #[inline]
    pub fn year(&self) -> i32 {
        self.int_par(YEAR_CODE)
    }
    #[inline]
    pub fn show_box_breadth(&self) -> i32 {
        self.int_par(SHOW_BOX_BREADTH_CODE)
    }
    #[inline]
    pub fn show_box_depth(&self) -> i32 {
        self.int_par(SHOW_BOX_DEPTH_CODE)
    }
    #[inline]
    pub fn hbadness(&self) -> i32 {
        self.int_par(HBADNESS_CODE)
    }
    #[inline]
    pub fn vbadness(&self) -> i32 {
        self.int_par(VBADNESS_CODE)
    }
    #[inline]
    pub fn pausing(&self) -> i32 {
        self.int_par(PAUSING_CODE)
    }
    #[inline]
    pub fn tracing_online(&self) -> i32 {
        self.int_par(TRACING_ONLINE_CODE)
    }
    #[inline]
    pub fn tracing_macros(&self) -> i32 {
        self.int_par(TRACING_MACROS_CODE)
    }
    #[inline]
    pub fn tracing_stats(&self) -> i32 {
        self.int_par(TRACING_STATS_CODE)
    }
    #[inline]
    pub fn tracing_paragraphs(&self) -> i32 {
        self.int_par(TRACING_PARAGRAPHS_CODE)
    }
    #[inline]
    pub fn tracing_pages(&self) -> i32 {
        self.int_par(TRACING_PAGES_CODE)
    }
    #[inline]
    pub fn tracing_output(&self) -> i32 {
        self.int_par(TRACING_OUTPUT_CODE)
    }
    #[inline]
    pub fn tracing_lost_chars(&self) -> i32 {
        self.int_par(TRACING_LOST_CHARS_CODE)
    }
    #[inline]
    pub fn tracing_commands(&self) -> i32 {
        self.int_par(TRACING_COMMANDS_CODE)
    }
    #[inline]
    pub fn tracing_restores(&self) -> i32 {
        self.int_par(TRACING_RESTORES_CODE)
    }
    #[inline]
    pub fn uc_hyph(&self) -> i32 {
        self.int_par(UC_HYPH_CODE)
    }
    #[inline]
    pub fn output_penalty(&self) -> i32 {
        self.int_par(OUTPUT_PENALTY_CODE)
    }
    #[inline]
    pub fn max_dead_cycles(&self) -> i32 {
        self.int_par(MAX_DEAD_CYCLES_CODE)
    }
    #[inline]
    pub fn hang_after(&self) -> i32 {
        self.int_par(HANG_AFTER_CODE)
    }
    #[inline]
    pub fn floating_penalty(&self) -> i32 {
        self.int_par(FLOATING_PENALTY_CODE)
    }
    #[inline]
    pub fn global_defs(&self) -> i32 {
        self.int_par(GLOBAL_DEFS_CODE)
    }
    #[inline]
    pub fn cur_fam(&self) -> i32 {
        self.int_par(CUR_FAM_CODE)
    }
    #[inline]
    pub fn escape_char(&self) -> i32 {
        self.int_par(ESCAPE_CHAR_CODE)
    }
    #[inline]
    pub fn default_hyphen_char(&self) -> i32 {
        self.int_par(DEFAULT_HYPHEN_CHAR_CODE)
    }
    #[inline]
    pub fn default_skew_char(&self) -> i32 {
        self.int_par(DEFAULT_SKEW_CHAR_CODE)
    }
    #[inline]
    pub fn end_line_char(&self) -> i32 {
        self.int_par(END_LINE_CHAR_CODE)
    }
    #[inline]
    pub fn new_line_char(&self) -> i32 {
        self.int_par(NEW_LINE_CHAR_CODE)
    }
    #[inline]
    pub fn language(&self) -> i32 {
        self.int_par(LANGUAGE_CODE)
    }
    #[inline]
    pub fn left_hyphen_min(&self) -> i32 {
        self.int_par(LEFT_HYPHEN_MIN_CODE)
    }
    #[inline]
    pub fn right_hyphen_min(&self) -> i32 {
        self.int_par(RIGHT_HYPHEN_MIN_CODE)
    }
    #[inline]
    pub fn holding_inserts(&self) -> i32 {
        self.int_par(HOLDING_INSERTS_CODE)
    }
    #[inline]
    pub fn error_context_lines(&self) -> i32 {
        self.int_par(ERROR_CONTEXT_LINES_CODE)
    }
    #[inline]
    pub fn tracing_assigns(&self) -> i32 {
        self.int_par(TRACING_ASSIGNS_CODE)
    }
    #[inline]
    pub fn tracing_groups(&self) -> i32 {
        self.int_par(TRACING_GROUPS_CODE)
    }
    #[inline]
    pub fn tracing_ifs(&self) -> i32 {
        self.int_par(TRACING_IFS_CODE)
    }
    #[inline]
    pub fn tracing_scan_tokens(&self) -> i32 {
        self.int_par(TRACING_SCAN_TOKENS_CODE)
    }
    #[inline]
    pub fn tracing_nesting(&self) -> i32 {
        self.int_par(TRACING_NESTING_CODE)
    }
    #[inline]
    pub fn pre_display_direction(&self) -> i32 {
        self.int_par(PRE_DISPLAY_DIRECTION_CODE)
    }
    #[inline]
    pub fn last_line_fit(&self) -> i32 {
        self.int_par(LAST_LINE_FIT_CODE)
    }
    #[inline]
    pub fn saving_vdiscards(&self) -> i32 {
        self.int_par(SAVING_VDISCARDS_CODE)
    }
    #[inline]
    pub fn saving_hyph_codes(&self) -> i32 {
        self.int_par(SAVING_HYPH_CODES_CODE)
    }
    #[inline]
    pub fn texxet_state(&self) -> i32 {
        self.int_par(TEXXET_STATE_CODE)
    }
    #[inline]
    pub fn pdf_output(&self) -> i32 {
        self.int_par(PDF_OUTPUT_CODE)
    }
    #[inline]
    pub fn pdf_compress_level(&self) -> i32 {
        self.int_par(PDF_COMPRESS_LEVEL_CODE)
    }
    #[inline]
    pub fn pdf_decimal_digits(&self) -> i32 {
        self.int_par(PDF_DECIMAL_DIGITS_CODE)
    }
    #[inline]
    pub fn pdf_move_chars(&self) -> i32 {
        self.int_par(PDF_MOVE_CHARS_CODE)
    }
    #[inline]
    pub fn pdf_image_resolution(&self) -> i32 {
        self.int_par(PDF_IMAGE_RESOLUTION_CODE)
    }
    #[inline]
    pub fn pdf_pk_resolution(&self) -> i32 {
        self.int_par(PDF_PK_RESOLUTION_CODE)
    }
    #[inline]
    pub fn pdf_unique_resname(&self) -> i32 {
        self.int_par(PDF_UNIQUE_RESNAME_CODE)
    }
    #[inline]
    pub fn pdf_option_always_use_pdfpagebox(&self) -> i32 {
        self.int_par(PDF_OPTION_ALWAYS_USE_PDFPAGEBOX_CODE)
    }
    #[inline]
    pub fn pdf_option_pdf_inclusion_errorlevel(&self) -> i32 {
        self.int_par(PDF_OPTION_PDF_INCLUSION_ERRORLEVEL_CODE)
    }
    #[inline]
    pub fn pdf_major_version(&self) -> i32 {
        self.int_par(PDF_MAJOR_VERSION_CODE)
    }
    #[inline]
    pub fn pdf_minor_version(&self) -> i32 {
        self.int_par(PDF_MINOR_VERSION_CODE)
    }
    #[inline]
    pub fn pdf_force_pagebox(&self) -> i32 {
        self.int_par(PDF_FORCE_PAGEBOX_CODE)
    }
    #[inline]
    pub fn pdf_pagebox(&self) -> i32 {
        self.int_par(PDF_PAGEBOX_CODE)
    }
    #[inline]
    pub fn pdf_inclusion_errorlevel(&self) -> i32 {
        self.int_par(PDF_INCLUSION_ERRORLEVEL_CODE)
    }
    #[inline]
    pub fn pdf_gamma(&self) -> i32 {
        self.int_par(PDF_GAMMA_CODE)
    }
    #[inline]
    pub fn pdf_image_gamma(&self) -> i32 {
        self.int_par(PDF_IMAGE_GAMMA_CODE)
    }
    #[inline]
    pub fn pdf_image_hicolor(&self) -> i32 {
        self.int_par(PDF_IMAGE_HICOLOR_CODE)
    }
    #[inline]
    pub fn pdf_image_apply_gamma(&self) -> i32 {
        self.int_par(PDF_IMAGE_APPLY_GAMMA_CODE)
    }
    #[inline]
    pub fn pdf_adjust_spacing(&self) -> i32 {
        self.int_par(PDF_ADJUST_SPACING_CODE)
    }
    #[inline]
    pub fn pdf_protrude_chars(&self) -> i32 {
        self.int_par(PDF_PROTRUDE_CHARS_CODE)
    }
    #[inline]
    pub fn pdf_tracing_fonts(&self) -> i32 {
        self.int_par(PDF_TRACING_FONTS_CODE)
    }
    #[inline]
    pub fn pdf_objcompresslevel(&self) -> i32 {
        self.int_par(PDF_OBJCOMPRESSLEVEL_CODE)
    }
    #[inline]
    pub fn pdf_adjust_interword_glue(&self) -> i32 {
        self.int_par(PDF_ADJUST_INTERWORD_GLUE_CODE)
    }
    #[inline]
    pub fn pdf_prepend_kern(&self) -> i32 {
        self.int_par(PDF_PREPEND_KERN_CODE)
    }
    #[inline]
    pub fn pdf_append_kern(&self) -> i32 {
        self.int_par(PDF_APPEND_KERN_CODE)
    }
    #[inline]
    pub fn pdf_gen_tounicode(&self) -> i32 {
        self.int_par(PDF_GEN_TOUNICODE_CODE)
    }
    #[inline]
    pub fn pdf_draftmode(&self) -> i32 {
        self.int_par(PDF_DRAFTMODE_CODE)
    }
    #[inline]
    pub fn pdf_inclusion_copy_fonts(&self) -> i32 {
        self.int_par(PDF_INCLUSION_COPY_FONTS_CODE)
    }
    #[inline]
    pub fn pdf_suppress_warning_dup_dest(&self) -> i32 {
        self.int_par(PDF_SUPPRESS_WARNING_DUP_DEST_CODE)
    }
    #[inline]
    pub fn pdf_suppress_warning_dup_map(&self) -> i32 {
        self.int_par(PDF_SUPPRESS_WARNING_DUP_MAP_CODE)
    }
    #[inline]
    pub fn pdf_suppress_warning_page_group(&self) -> i32 {
        self.int_par(PDF_SUPPRESS_WARNING_PAGE_GROUP_CODE)
    }
    #[inline]
    pub fn pdf_info_omit_date(&self) -> i32 {
        self.int_par(PDF_INFO_OMIT_DATE_CODE)
    }
    #[inline]
    pub fn pdf_suppress_ptex_info(&self) -> i32 {
        self.int_par(PDF_SUPPRESS_PTEX_INFO_CODE)
    }
    #[inline]
    pub fn pdf_omit_charset(&self) -> i32 {
        self.int_par(PDF_OMIT_CHARSET_CODE)
    }
    #[inline]
    pub fn pdf_ptex_use_underscore(&self) -> i32 {
        self.int_par(PDF_PTEX_USE_UNDERSCORE_CODE)
    }
    #[inline]
    pub fn pdf_omit_info_dict(&self) -> i32 {
        self.int_par(PDF_OMIT_INFO_DICT_CODE)
    }
    #[inline]
    pub fn synctex(&self) -> i32 {
        self.int_par(SYNCTEX_CODE)
    }
    #[inline]
    pub fn show_stream(&self) -> i32 {
        self.int_par(SHOW_STREAM_CODE)
    }
    #[inline]
    pub fn tracing_stack_levels(&self) -> i32 {
        self.int_par(TRACING_STACK_LEVELS_CODE)
    }
    #[inline]
    pub fn partoken_context(&self) -> i32 {
        self.int_par(PARTOKEN_CONTEXT_CODE)
    }
    #[inline]
    pub fn pdf_omit_procset(&self) -> i32 {
        self.int_par(PDF_OMIT_PROCSET_CODE)
    }
    #[inline]
    pub fn use_glyph_metrics(&self) -> i32 {
        self.int_par(XETEX_USE_GLYPH_METRICS_CODE)
    }
    #[inline]
    pub fn inter_char_token_state(&self) -> i32 {
        self.int_par(XETEX_INTER_CHAR_TOKEN_STATE_CODE)
    }
    #[inline]
    pub fn dash_break_state(&self) -> i32 {
        self.int_par(XETEX_DASH_BREAK_STATE_CODE)
    }
    #[inline]
    pub fn input_normalization(&self) -> i32 {
        self.int_par(XETEX_INPUT_NORMALIZATION_CODE)
    }
    #[inline]
    pub fn tracing_fonts(&self) -> i32 {
        self.int_par(XETEX_TRACING_FONTS_CODE)
    }
    #[inline]
    pub fn interword_space_shaping(&self) -> i32 {
        self.int_par(XETEX_INTERWORD_SPACE_SHAPING_CODE)
    }
    #[inline]
    pub fn generate_actual_text(&self) -> i32 {
        self.int_par(XETEX_GENERATE_ACTUAL_TEXT_CODE)
    }
    #[inline]
    pub fn hyphenatable_length(&self) -> i32 {
        self.int_par(XETEX_HYPHENATABLE_LENGTH_CODE)
    }
    #[inline]
    pub fn upwards_mode(&self) -> i32 {
        self.int_par(XETEX_UPWARDS_MODE_CODE)
    }
    #[inline]
    pub fn linebreak_penalty(&self) -> i32 {
        self.int_par(XETEX_LINEBREAK_PENALTY_CODE)
    }
    #[inline]
    pub fn suppress_font_not_found_error(&self) -> i32 {
        self.int_par(SUPPRESS_FONT_NOT_FOUND_ERROR_CODE)
    }
    #[inline]
    pub fn par_indent(&self) -> i32 {
        self.dimen_par(PAR_INDENT_CODE)
    }
    #[inline]
    pub fn math_surround(&self) -> i32 {
        self.dimen_par(MATH_SURROUND_CODE)
    }
    #[inline]
    pub fn line_skip_limit(&self) -> i32 {
        self.dimen_par(LINE_SKIP_LIMIT_CODE)
    }
    #[inline]
    pub fn hsize(&self) -> i32 {
        self.dimen_par(HSIZE_CODE)
    }
    #[inline]
    pub fn vsize(&self) -> i32 {
        self.dimen_par(VSIZE_CODE)
    }
    #[inline]
    pub fn max_depth(&self) -> i32 {
        self.dimen_par(MAX_DEPTH_CODE)
    }
    #[inline]
    pub fn split_max_depth(&self) -> i32 {
        self.dimen_par(SPLIT_MAX_DEPTH_CODE)
    }
    #[inline]
    pub fn box_max_depth(&self) -> i32 {
        self.dimen_par(BOX_MAX_DEPTH_CODE)
    }
    #[inline]
    pub fn hfuzz(&self) -> i32 {
        self.dimen_par(HFUZZ_CODE)
    }
    #[inline]
    pub fn vfuzz(&self) -> i32 {
        self.dimen_par(VFUZZ_CODE)
    }
    #[inline]
    pub fn delimiter_shortfall(&self) -> i32 {
        self.dimen_par(DELIMITER_SHORTFALL_CODE)
    }
    #[inline]
    pub fn null_delimiter_space(&self) -> i32 {
        self.dimen_par(NULL_DELIMITER_SPACE_CODE)
    }
    #[inline]
    pub fn script_space(&self) -> i32 {
        self.dimen_par(SCRIPT_SPACE_CODE)
    }
    #[inline]
    pub fn pre_display_size(&self) -> i32 {
        self.dimen_par(PRE_DISPLAY_SIZE_CODE)
    }
    #[inline]
    pub fn display_width(&self) -> i32 {
        self.dimen_par(DISPLAY_WIDTH_CODE)
    }
    #[inline]
    pub fn display_indent(&self) -> i32 {
        self.dimen_par(DISPLAY_INDENT_CODE)
    }
    #[inline]
    pub fn overfull_rule(&self) -> i32 {
        self.dimen_par(OVERFULL_RULE_CODE)
    }
    #[inline]
    pub fn hang_indent(&self) -> i32 {
        self.dimen_par(HANG_INDENT_CODE)
    }
    #[inline]
    pub fn h_offset(&self) -> i32 {
        self.dimen_par(H_OFFSET_CODE)
    }
    #[inline]
    pub fn v_offset(&self) -> i32 {
        self.dimen_par(V_OFFSET_CODE)
    }
    #[inline]
    pub fn emergency_stretch(&self) -> i32 {
        self.dimen_par(EMERGENCY_STRETCH_CODE)
    }
    #[inline]
    pub fn pdf_h_origin(&self) -> i32 {
        self.dimen_par(PDF_H_ORIGIN_CODE)
    }
    #[inline]
    pub fn pdf_v_origin(&self) -> i32 {
        self.dimen_par(PDF_V_ORIGIN_CODE)
    }
    #[inline]
    pub fn pdf_page_width(&self) -> i32 {
        self.dimen_par(PDF_PAGE_WIDTH_CODE)
    }
    #[inline]
    pub fn pdf_page_height(&self) -> i32 {
        self.dimen_par(PDF_PAGE_HEIGHT_CODE)
    }
    #[inline]
    pub fn pdf_link_margin(&self) -> i32 {
        self.dimen_par(PDF_LINK_MARGIN_CODE)
    }
    #[inline]
    pub fn pdf_dest_margin(&self) -> i32 {
        self.dimen_par(PDF_DEST_MARGIN_CODE)
    }
    #[inline]
    pub fn pdf_thread_margin(&self) -> i32 {
        self.dimen_par(PDF_THREAD_MARGIN_CODE)
    }
    #[inline]
    pub fn pdf_first_line_height(&self) -> i32 {
        self.dimen_par(PDF_FIRST_LINE_HEIGHT_CODE)
    }
    #[inline]
    pub fn pdf_last_line_depth(&self) -> i32 {
        self.dimen_par(PDF_LAST_LINE_DEPTH_CODE)
    }
    #[inline]
    pub fn pdf_each_line_height(&self) -> i32 {
        self.dimen_par(PDF_EACH_LINE_HEIGHT_CODE)
    }
    #[inline]
    pub fn pdf_each_line_depth(&self) -> i32 {
        self.dimen_par(PDF_EACH_LINE_DEPTH_CODE)
    }
    #[inline]
    pub fn pdf_ignored_dimen(&self) -> i32 {
        self.dimen_par(PDF_IGNORED_DIMEN_CODE)
    }
    #[inline]
    pub fn pdf_px_dimen(&self) -> i32 {
        self.dimen_par(PDF_PX_DIMEN_CODE)
    }
    #[inline]
    pub fn line_skip(&self) -> i32 {
        self.glue_par(LINE_SKIP_CODE)
    }
    #[inline]
    pub fn baseline_skip(&self) -> i32 {
        self.glue_par(BASELINE_SKIP_CODE)
    }
    #[inline]
    pub fn par_skip(&self) -> i32 {
        self.glue_par(PAR_SKIP_CODE)
    }
    #[inline]
    pub fn above_display_skip(&self) -> i32 {
        self.glue_par(ABOVE_DISPLAY_SKIP_CODE)
    }
    #[inline]
    pub fn below_display_skip(&self) -> i32 {
        self.glue_par(BELOW_DISPLAY_SKIP_CODE)
    }
    #[inline]
    pub fn above_display_short_skip(&self) -> i32 {
        self.glue_par(ABOVE_DISPLAY_SHORT_SKIP_CODE)
    }
    #[inline]
    pub fn below_display_short_skip(&self) -> i32 {
        self.glue_par(BELOW_DISPLAY_SHORT_SKIP_CODE)
    }
    #[inline]
    pub fn left_skip(&self) -> i32 {
        self.glue_par(LEFT_SKIP_CODE)
    }
    #[inline]
    pub fn right_skip(&self) -> i32 {
        self.glue_par(RIGHT_SKIP_CODE)
    }
    #[inline]
    pub fn top_skip(&self) -> i32 {
        self.glue_par(TOP_SKIP_CODE)
    }
    #[inline]
    pub fn split_top_skip(&self) -> i32 {
        self.glue_par(SPLIT_TOP_SKIP_CODE)
    }
    #[inline]
    pub fn tab_skip(&self) -> i32 {
        self.glue_par(TAB_SKIP_CODE)
    }
    #[inline]
    pub fn space_skip(&self) -> i32 {
        self.glue_par(SPACE_SKIP_CODE)
    }
    #[inline]
    pub fn xspace_skip(&self) -> i32 {
        self.glue_par(XSPACE_SKIP_CODE)
    }
    #[inline]
    pub fn par_fill_skip(&self) -> i32 {
        self.glue_par(PAR_FILL_SKIP_CODE)
    }
    #[inline]
    pub fn thin_mu_skip(&self) -> i32 {
        self.glue_par(THIN_MU_SKIP_CODE)
    }
    #[inline]
    pub fn med_mu_skip(&self) -> i32 {
        self.glue_par(MED_MU_SKIP_CODE)
    }
    #[inline]
    pub fn thick_mu_skip(&self) -> i32 {
        self.glue_par(THICK_MU_SKIP_CODE)
    }
    #[inline]
    pub fn output_routine(&self) -> i32 {
        self.equiv(OUTPUT_ROUTINE_LOC)
    }
    #[inline]
    pub fn every_par(&self) -> i32 {
        self.equiv(EVERY_PAR_LOC)
    }
    #[inline]
    pub fn every_math(&self) -> i32 {
        self.equiv(EVERY_MATH_LOC)
    }
    #[inline]
    pub fn every_display(&self) -> i32 {
        self.equiv(EVERY_DISPLAY_LOC)
    }
    #[inline]
    pub fn every_hbox(&self) -> i32 {
        self.equiv(EVERY_HBOX_LOC)
    }
    #[inline]
    pub fn every_vbox(&self) -> i32 {
        self.equiv(EVERY_VBOX_LOC)
    }
    #[inline]
    pub fn every_job(&self) -> i32 {
        self.equiv(EVERY_JOB_LOC)
    }
    #[inline]
    pub fn every_cr(&self) -> i32 {
        self.equiv(EVERY_CR_LOC)
    }
    #[inline]
    pub fn err_help(&self) -> i32 {
        self.equiv(ERR_HELP_LOC)
    }
    #[inline]
    pub fn every_eof(&self) -> i32 {
        self.equiv(EVERY_EOF_LOC)
    }
    #[inline]
    pub fn pdf_pages_attr(&self) -> i32 {
        self.equiv(PDF_PAGES_ATTR_LOC)
    }
    #[inline]
    pub fn pdf_page_attr(&self) -> i32 {
        self.equiv(PDF_PAGE_ATTR_LOC)
    }
    #[inline]
    pub fn pdf_page_resources(&self) -> i32 {
        self.equiv(PDF_PAGE_RESOURCES_LOC)
    }
    #[inline]
    pub fn pdf_pk_mode(&self) -> i32 {
        self.equiv(PDF_PK_MODE_LOC)
    }
    #[inline]
    pub fn par_shape_ptr(&self) -> i32 {
        self.equiv(PAR_SHAPE_LOC)
    }
    #[inline]
    pub fn inter_line_penalties_ptr(&self) -> i32 {
        self.equiv(INTER_LINE_PENALTIES_LOC)
    }
    #[inline]
    pub fn club_penalties_ptr(&self) -> i32 {
        self.equiv(CLUB_PENALTIES_LOC)
    }
    #[inline]
    pub fn widow_penalties_ptr(&self) -> i32 {
        self.equiv(WIDOW_PENALTIES_LOC)
    }
    #[inline]
    pub fn display_widow_penalties_ptr(&self) -> i32 {
        self.equiv(DISPLAY_WIDOW_PENALTIES_LOC)
    }
}
