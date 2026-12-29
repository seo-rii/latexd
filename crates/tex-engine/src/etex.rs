//! Additions of e-TeX to the internal quantities: enquiries about the state of
//! the engine, about glue, fonts and paragraph shapes, and the arrays of
//! penalties.

use crate::constants::*;
use crate::expressions::Quantity;
use crate::extcodes::*;
use crate::state::*;
use crate::xetexcodes::*;

impl Engine {
    /// The quantity `code` of the command `last_item` that TeX does not have.
    pub(crate) fn scan_extended_item(&mut self, code: i32, level: i32, negative: bool) -> R {
        #[cfg(feature = "luatex")]
        if code == crate::luatex::VERSION_CODE {
            return self.finish_quantity(Quantity::from_int(117), INT_VAL, level, negative);
        }
        if code == XETEX_VERSION_CODE {
            let value = Quantity::from_int(XETEX_VERSION);
            return self.finish_quantity(value, INT_VAL, level, negative);
        }
        #[cfg(feature = "opentype")]
        if code == XETEX_PDF_PAGE_COUNT {
            let value = Quantity::from_int(self.scan_pdf_page_count()?);
            return self.finish_quantity(value, INT_VAL, level, negative);
        }
        #[cfg(feature = "opentype")]
        if crate::nativefont::QUERIES.contains(&code) {
            let (value, kind) = self.scan_font_query(code)?;
            return self.finish_quantity(Quantity::from_int(value), kind, level, negative);
        }
        if code >= MU_TO_GLUE_CODE {
            return self.scan_computed_item(code, level, negative);
        }
        let value = match code {
            LAST_NODE_TYPE_CODE => self.current_node_type(),
            ETEX_VERSION_CODE => ETEX_VERSION,
            CURRENT_GROUP_LEVEL_CODE => self.cur_level - LEVEL_ONE,
            CURRENT_GROUP_TYPE_CODE => self.cur_group,
            CURRENT_IF_LEVEL_CODE => self.condition_level(),
            CURRENT_IF_TYPE_CODE => self.condition_type(),
            CURRENT_IF_BRANCH_CODE => self.condition_branch(),
            FONT_CHAR_WD_CODE..=FONT_CHAR_IC_CODE => self.scan_font_char(code)?,
            PAR_SHAPE_LENGTH_CODE..=PAR_SHAPE_DIMEN_CODE => self.scan_par_shape_item(code)?,
            GLUE_STRETCH_CODE | GLUE_SHRINK_CODE => self.scan_elastic(code)?.amount,
            GLUE_STRETCH_ORDER_CODE | GLUE_SHRINK_ORDER_CODE => self.scan_elastic(code)?.order,
            _ => 0,
        };
        let kind = if code < FONT_CHAR_WD_CODE {
            INT_VAL
        } else {
            DIMEN_VAL
        };
        self.finish_quantity(Quantity::from_int(value), kind, level, negative)
    }

    /// Glue conversions and expressions.
    fn scan_computed_item(&mut self, code: i32, level: i32, negative: bool) -> R {
        let (value, kind) = match code {
            MU_TO_GLUE_CODE => {
                self.scan_glue(MU_VAL)?;
                (self.take_glue(), GLUE_VAL)
            }
            GLUE_TO_MU_CODE => {
                self.scan_glue(GLUE_VAL)?;
                (self.take_glue(), MU_VAL)
            }
            _ => {
                let kind = code - EXPR_CODE;
                (self.scan_expression(kind)?, kind)
            }
        };
        self.finish_quantity(value, kind, level, negative)
    }

    /// Sections 429 and 430 for a value that no register shares: sets `cur_val`
    /// and `cur_val_level`.
    fn finish_quantity(
        &mut self,
        mut value: Quantity,
        mut kind: i32,
        level: i32,
        negative: bool,
    ) -> R {
        while kind > level {
            if kind == MU_VAL {
                self.mu_error()?;
            }
            kind -= 1;
        }
        if negative {
            value = value.negated();
        }
        self.cur_val = if kind >= GLUE_VAL {
            self.quantity_spec(value)
        } else {
            value.width
        };
        self.cur_val_level = kind;
        Ok(())
    }

    /// `\lastnodetype`: -1 for an empty list, 0 for a character, else one more
    /// than the type of the node. All math items count as one type.
    fn current_node_type(&self) -> i32 {
        let ListState { mode, head, .. } = self.cur_list;
        let tail = self.last_item();
        if mode == 0 {
            -1
        } else if tail == head {
            if mode == VMODE {
                self.last_node_type
            } else {
                -1
            }
        } else if self.is_char_node(tail) {
            0
        } else {
            self.type_(tail).min(STYLE_NODE) + 1
        }
    }

    /// A missing character measures as glyph zero for a native font and as
    /// zero in every dimension for a TFM font.
    fn scan_font_char(&mut self, code: i32) -> R<Scaled> {
        self.scan_font_ident()?;
        let f = self.cur_val;
        self.scan_char_num()?;
        let c = self.cur_val;
        #[cfg(feature = "opentype")]
        if let Some(instance) = &self.fnt(f).native {
            let Some(c) = char::from_u32(c as u32) else {
                return Ok(0);
            };
            let glyph = match self.config.program {
                #[cfg(feature = "luatex")]
                Program::LuaTex => instance.lua_glyph_metrics(instance.glyph_of(c)),
                _ => instance.character(c),
            };
            return Ok(match code {
                FONT_CHAR_WD_CODE => glyph.width,
                FONT_CHAR_HT_CODE => glyph.height,
                FONT_CHAR_DP_CODE => glyph.depth,
                _ => glyph.italic_correction,
            });
        }
        if !self.font_has_char(f, c) {
            return Ok(0);
        }
        let i = self.char_info(f, c);
        Ok(match code {
            FONT_CHAR_WD_CODE => self.char_width(f, i),
            FONT_CHAR_HT_CODE => self.char_height(f, self.height_depth(i)),
            FONT_CHAR_DP_CODE => self.char_depth(f, self.height_depth(i)),
            _ => self.char_italic(f, i),
        })
    }

    /// `\parshapeindent`, `\parshapelength` and `\parshapedimen`: the last line
    /// stands for all lines after it.
    fn scan_par_shape_item(&mut self, code: i32) -> R<Scaled> {
        self.scan_int()?;
        let n = self.cur_val;
        let shape = self.par_shape_ptr();
        if shape == NULL || n <= 0 {
            return Ok(0);
        }
        let (line, length) = match code {
            PAR_SHAPE_INDENT_CODE => (n, false),
            PAR_SHAPE_LENGTH_CODE => (n, true),
            _ => ((n - 1) / 2 + 1, n % 2 == 0),
        };
        let line = line.min(self.info(shape));
        Ok(self.mem_sc(shape + 2 * line - i32::from(!length)))
    }

    /// The stretch or shrink component of the glue that follows.
    fn scan_elastic(&mut self, code: i32) -> R<crate::expressions::Elastic> {
        self.scan_glue(GLUE_VAL)?;
        let glue = self.take_glue();
        Ok(match code {
            GLUE_STRETCH_CODE | GLUE_STRETCH_ORDER_CODE => glue.stretch,
            _ => glue.shrink,
        })
    }

    /// `\interlinepenalties` and its relatives as numbers: the length of the array
    /// for the operand 0, else one of the values. The last one stands for all that
    /// follow.
    pub(crate) fn scan_penalty_item(&mut self, loc: Ptr) -> R<i32> {
        self.scan_int()?;
        let (j, p) = (self.cur_val, self.equiv(loc));
        Ok(if p == NULL || j < 0 {
            0
        } else if j == 0 {
            self.info(p)
        } else {
            self.mem_sc(p + j.min(self.info(p)))
        })
    }

    /// An array of penalties in a trace: its length and the first value.
    pub(crate) fn show_penalty_array(&mut self, p: Ptr) {
        if p == NULL {
            self.print_char(i32::from(b'0'));
            return;
        }
        let n = self.info(p);
        self.print_int(n);
        self.print_char(i32::from(b' '));
        self.print_int(self.mem_sc(p + 1));
        if n > 1 {
            self.print_esc("ETC.");
        }
    }

    /// `\interactionmode=<number>`
    pub(crate) fn set_interaction_mode(&mut self) -> R {
        self.scan_optional_equals()?;
        self.scan_int()?;
        if self.cur_val < BATCH_MODE || self.cur_val > ERROR_STOP_MODE {
            self.print_err("Bad interaction mode");
            self.help(&[
                "Modes are 0=batch, 1=nonstop, 2=scroll, and",
                "3=errorstop. Proceed, and I'll ignore this case.",
            ]);
            return self.int_error(self.cur_val);
        }
        self.new_interaction(self.cur_val);
        Ok(())
    }
}
