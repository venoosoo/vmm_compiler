use super::*;

use crate::{
    Ir::{expr::*, stmt::CapturedValue},
    shared::{gen_module_func_name, is_bin_op, precedence, transform_module_name},
};

impl<'a> Parser<'a> {
    fn parse_struct_expr(&mut self, struct_name: &String) -> Option<Expr> {
        let mut fields = Vec::new();

        self.expect(TokenType::OpenScope);

        while self.peek(0).token != TokenType::CloseScope {
            let name_token = self.consume();
            if name_token.token != TokenType::Var {
                println!("name_token: {:?}", name_token);
                self::panic!("expected field name in struct init");
            }

            let field_name = self.unwrap_expect(name_token.value)?;
            self.expect(TokenType::Colon);
            let value = self.parse_expr()?;

            fields.push((field_name, value));
            if self.peek(0).token != TokenType::CloseScope {
                self.expect(TokenType::Coma);
            }
        }
        self.expect(TokenType::CloseScope);
        let expr_ty = ExprType::StructInit {
            fields,
            struct_name_ty: struct_name.clone(),
        };
        Some(Expr {
            ty: expr_ty,
            file: self.current_file.clone(),
            line: self.line,
            col: self.col,
        })
    }

    fn parse_init_array(&mut self) -> Option<Expr> {
        let mut elements = Vec::new();

        while self.peek(0).token != TokenType::CloseScope {
            elements.push(self.parse_expr()?);
            if self.peek(0).token == TokenType::Coma {
                self.consume();
            }
        }

        self.expect(TokenType::CloseScope);

        let expr_ty = ExprType::ArrayInit { elements };
        Some(Expr {
            ty: expr_ty,
            file: self.current_file.clone(),
            line: self.line,
            col: self.col,
        })
    }

    fn parse_match_field(&mut self) -> Option<MatchLeftValue> {
        let base = self.peek(0).value.clone().unwrap();
        if base == "_" {
            self.consume();
            return Some(MatchLeftValue::Enum {
                base,
                value: "_".to_string(),
                args: Vec::new(),
            });
        }
        if self.peek(1).token == TokenType::Colon {
            self.consume();
            self.expect(TokenType::Colon);
            self.expect(TokenType::Colon);
            let value = self.consume().value.unwrap();
            let mut args: Vec<String> = Vec::new();
            if self.peek(0).token == TokenType::OpenParen {
                self.expect(TokenType::OpenParen);
                while self.peek(0).token != TokenType::CloseParen {
                    let name = self.consume().value.unwrap();
                    args.push(name);
                    if self.peek(0).token == TokenType::Coma {
                        self.consume();
                    }
                }
                self.expect(TokenType::CloseParen);
            }
            return Some(MatchLeftValue::Enum { base, value, args });
        } else {
            let left = self.parse_expr()?;
            return Some(MatchLeftValue::Expr { expr: left });
        }
    }

    pub fn parse_match(&mut self) -> Option<Expr> {
        self.expect(TokenType::Match);
        let expr = self.parse_expr()?;
        self.expect(TokenType::OpenScope);
        let mut variants: Vec<MatchField> = Vec::new();
        while self.peek(0).token != TokenType::CloseScope {
            let left = self.parse_match_field()?;
            self.expect(TokenType::Eq);
            self.expect(TokenType::More);
            let stmt = self.parse_stmt()?;
            let res = MatchField { left, right: stmt };
            variants.push(res);
            if self.peek(0).token == TokenType::Coma {
                self.expect(TokenType::Coma);
            }
        }
        self.expect(TokenType::CloseScope);
        Some(Expr {
            ty: ExprType::Match {
                expr: Box::new(expr),
                variants,
            },
            file: self.current_file.clone(),
            line: self.line,
            col: self.col,
        })
    }

    pub fn parse_primary(&mut self) -> Option<Expr> {
        if let Some(key) = self.peek(0).value.clone() {
            if let Some(candidates) = self.prefix_macro_table.get(&key).cloned() {
                let start_pos = self.pos;

                for mac in candidates {
                    self.pos = start_pos;
                    let mut bindings = HashMap::new();

                    if self.match_macro_pattern(&mac.pattern, &mut bindings) {
                        return self.expand_macro_expr(&mac.code, &bindings);
                    }
                }

                self.pos = start_pos;
            }
        }
        match self.peek(0).token {
            TokenType::Var => {
                let token = self.consume();
                let token_value = token.value.unwrap();
                if self.is_struct(&token_value) && self.peek(0).token == TokenType::OpenScope {
                    return self.parse_struct_expr(&token_value);
                } else {
                    let expr_ty = ExprType::Variable(token_value);
                    return Some(Expr {
                        ty: expr_ty,
                        file: token.file.clone(),
                        line: token.line,
                        col: token.col,
                    });
                }
            }
            TokenType::Match => {
                return Some(self.parse_match()?);
            }

            TokenType::Num => {
                let token = self.consume();
                let expr_ty = ExprType::Number(token.value.unwrap().parse().unwrap());
                return Some(Expr {
                    ty: expr_ty,
                    file: token.file.clone(),
                    line: token.line,
                    col: token.col,
                });
            }
            TokenType::HexNum => {
                let token = self.consume();
                let token_value = &token.value.unwrap();
                let expr_ty = ExprType::Number(i64::from_str_radix(token_value, 16).unwrap());
                return Some(Expr {
                    ty: expr_ty,
                    file: token.file,
                    line: token.line,
                    col: token.col,
                });
            }
            TokenType::OctalNum => {
                let token = self.consume();
                let token_value = &token.value.unwrap();

                let expr_ty = ExprType::Number(i64::from_str_radix(token_value, 8).unwrap());
                return Some(Expr {
                    ty: expr_ty,
                    file: token.file.clone(),
                    line: token.line,
                    col: token.col,
                });
            }
            TokenType::Mul => {
                let token = self.consume();
                let rhs = self.parse_primary()?;
                let expr_ty = ExprType::Deref(Box::new(rhs));
                return Some(Expr {
                    ty: expr_ty,
                    file: token.file.clone(),
                    line: token.line,
                    col: token.col,
                });
            }

            TokenType::Not => {
                let token = self.consume();
                let rhs = self.parse_primary()?;
                let expr_ty = ExprType::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(rhs),
                };
                return Some(Expr {
                    ty: expr_ty,
                    file: token.file.clone(),
                    line: token.line,
                    col: token.col,
                });
            }
            TokenType::Sub => {
                let token = self.consume();
                let rhs = self.parse_primary()?;
                let expr_ty = ExprType::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(rhs),
                };
                return Some(Expr {
                    ty: expr_ty,
                    file: token.file.clone(),
                    line: token.line,
                    col: token.col,
                });
            }

            TokenType::OpenScope => return self.parse_init_array(),

            TokenType::CharValue => {
                let token = self.consume();
                let s: i64 = token.value.unwrap().parse().unwrap();
                let expr_ty = ExprType::Number(s);
                return Some(Expr {
                    ty: expr_ty,
                    file: token.file.clone(),
                    line: token.line,
                    col: token.col,
                });
            }

            TokenType::String => {
                let token = self.consume();
                let str_value = token.value.unwrap();
                let expr_ty = ExprType::String { str: str_value };
                return Some(Expr {
                    ty: expr_ty,
                    file: token.file.clone(),
                    line: token.line,
                    col: token.col,
                });
            }

            TokenType::OpenParen => {
                self.expect(TokenType::OpenParen);
                let expr = self.parse_expr()?;
                self.expect(TokenType::CloseParen);
                return Some(expr);
            }

            TokenType::CompTimeFn => {
                self.expect(TokenType::CompTimeFn);
                if self.peek(0).token != TokenType::Var {
                    let token = self.consume();
                    self.error_at(
                        format!("Unexpected token at compile time fn: {:?}", token.token,),
                        token.line,
                        token.col,
                    );
                }
                let name = self.consume();
                let name_name = name.value.unwrap();
                self.expect(TokenType::OpenParen);
                let comptimefn = match &name_name.as_str() {
                    &"sizeof" => {
                        let pre_ptr = self.parse_ptr();
                        let ty = self.get_type()?;
                        let mut ty = self.parse_generic_types(ty)?;
                        let post_ptr = self.parse_ptr();
                        ty = self.apply_ptr(ty, pre_ptr + post_ptr);
                        ComptimeFn::SizeOf(ty)
                    }
                    &"target_os" => ComptimeFn::TargetOs,
                    _ => {
                        self.error_at(
                            format!("Unkown comp time function : {:?}", name_name),
                            name.line,
                            name.col,
                        );
                        return None;
                    }
                };
                self.expect(TokenType::CloseParen);
                return Some(Expr {
                    ty: ExprType::ComptimeFn(comptimefn),
                    file: name.file,
                    line: name.line,
                    col: name.col,
                });
            }

            _ => {
                let token = self.consume();
                self.error_at(
                    format!("Unexpected token: {:?}", token.token,),
                    token.line,
                    token.col,
                );
                Some(Expr {
                    ty: ExprType::Number(0),
                    file: token.file.clone(),
                    line: token.line,
                    col: token.col,
                })
            }
        }
    }

    pub fn expr_to_ident(&self, expr: Expr) -> String {
        match expr.ty {
            ExprType::Variable(var) => var,
            _ => self::panic!("in expr_to_ident got wrong type of expr: {:?}", expr),
        }
    }

    fn parse_unary(&mut self) -> Option<Expr> {
        match self.peek(0).token {
            TokenType::Mul => {
                self.consume();
                let rhs = self.parse_unary()?;
                let expr_ty = ExprType::Deref(Box::new(rhs));
                Some(Expr {
                    ty: expr_ty,
                    file: self.current_file.clone(),
                    line: self.line,
                    col: self.col,
                })
            }
            TokenType::Address => {
                self.consume();
                let rhs = self.parse_unary()?;
                let expr_ty = ExprType::Unary {
                    op: UnaryOp::GetAddr,
                    expr: Box::new(rhs),
                };
                return Some(Expr {
                    ty: expr_ty,
                    file: self.current_file.clone(),
                    line: self.line,
                    col: self.col,
                });
            }
            TokenType::Sub => {
                self.consume();
                let rhs = self.parse_unary()?;
                let expr_ty = ExprType::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(rhs),
                };
                Some(Expr {
                    ty: expr_ty,
                    file: self.current_file.clone(),
                    line: self.line,
                    col: self.col,
                })
            }
            TokenType::Not => {
                self.consume();
                let rhs = self.parse_unary()?;
                let expr_ty = ExprType::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(rhs),
                };
                return Some(Expr {
                    ty: expr_ty,
                    file: self.current_file.clone(),
                    line: self.line,
                    col: self.col,
                });
            }
            _ => self.parse_postfix_chain(),
        }
    }

    fn parse_module_call(&mut self, expr: Expr) -> Expr {
        let mut names = match &expr.ty {
            ExprType::Variable(name) => vec![name.clone()],
            _ => panic!("expected a variable module name, got: {:?}", expr.ty),
        };

        self.expect(TokenType::BitNot);
        names.push(self.consume().value.unwrap());

        while self.peek(0).token == TokenType::Dot {
            self.expect(TokenType::Dot);
            names.push(self.consume().value.unwrap());
        }

        let name = transform_module_name(&names);
        let mut new_expr = expr;
        new_expr.ty = ExprType::Variable(name);
        return new_expr;
    }

    fn parse_enum_expr_field(&mut self) -> Option<EnumExprField> {
        let name = self.consume().value.unwrap();
        self.expect(TokenType::Colon);
        let expr = self.parse_expr()?;
        if self.peek(0).token == TokenType::Coma {
            self.expect(TokenType::Coma);
        }
        return Some(EnumExprField { name, expr });
    }

    pub fn parse_postfix_chain(&mut self) -> Option<Expr> {
        let mut expr: Expr = self.parse_primary()?;
        loop {
            match self.peek(0).token {
                TokenType::OpenBracket => {
                    self.consume();
                    let index = self.parse_expr()?;
                    self.expect(TokenType::CloseBracket);
                    let expr_ty = ExprType::Index {
                        base: Box::new(expr),
                        index: Box::new(index),
                    };
                    expr = Expr {
                        ty: expr_ty,
                        file: self.current_file.clone(),
                        line: self.line,
                        col: self.col,
                    };
                }

                TokenType::As => {
                    self.consume();
                    let pre_ptr = self.parse_ptr();
                    let ty = self.get_type()?;
                    let post_ptr = self.parse_ptr();
                    let ty = self.apply_ptr(ty, pre_ptr + post_ptr);
                    let expr_ty = ExprType::Cast {
                        expr: Box::new(expr),
                        ty,
                    };
                    expr = Expr {
                        ty: expr_ty,
                        file: self.current_file.clone(),
                        line: self.line,
                        col: self.col,
                    };
                }
                TokenType::BitNot => {
                    expr = self.parse_module_call(expr);
                }

                TokenType::Dot => {
                    self.expect(TokenType::Dot);

                    let name = self.consume().value.expect("expected a name after '.'");

                    if self.peek(0).token == TokenType::BitNot {
                        // Previous expression is the first argument to the module call.
                        self.expect(TokenType::BitNot);

                        let module_name = name;
                        let func_name = self
                            .consume()
                            .value
                            .expect("expected a function name after '~'");

                        let name_ident = Expr {
                            ty: ExprType::Variable(gen_module_func_name(&module_name, &func_name)),
                            file: self.current_file.clone(),
                            line: self.line,
                            col: self.col,
                        };

                        let call = if self.peek(0).token == TokenType::Less {
                            self.parse_generic_call(name_ident)?
                        } else {
                            self.parse_call(name_ident)?
                        };

                        match call.ty {
                            ExprType::Call {
                                name,
                                generics,
                                mut args,
                            } => {
                                args.insert(0, expr);

                                expr = Expr {
                                    ty: ExprType::Call {
                                        name,
                                        generics,
                                        args,
                                    },
                                    file: self.current_file.clone(),
                                    line: self.line,
                                    col: self.col,
                                };
                            }
                            _ => unreachable!("expected a function call"),
                        }
                    } else if self.peek(0).token == TokenType::OpenParen
                        || self.peek(0).token == TokenType::Less
                    {
                        // vec.push(5) or vec.push<u32>(5)
                        let name_ident = Expr {
                            ty: ExprType::Variable(name),
                            file: self.current_file.clone(),
                            line: self.line,
                            col: self.col,
                        };

                        let call = if self.peek(0).token == TokenType::Less {
                            self.parse_generic_call(name_ident)?
                        } else {
                            self.parse_call(name_ident)?
                        };

                        match call.ty {
                            ExprType::Call {
                                name,
                                generics,
                                args,
                            } => {
                                let mut new_args = args;
                                new_args.insert(0, expr);

                                expr = Expr {
                                    ty: ExprType::Call {
                                        name,
                                        generics,
                                        args: new_args,
                                    },
                                    file: self.current_file.clone(),
                                    line: self.line,
                                    col: self.col,
                                };
                            }
                            _ => unreachable!("expected a function call"),
                        }
                    } else {
                        // vec.data or vec.data.length
                        expr = Expr {
                            ty: ExprType::StructMember {
                                base: Box::new(expr),
                                name,
                            },
                            file: self.current_file.clone(),
                            line: self.line,
                            col: self.col,
                        };
                    }
                }

                TokenType::Access => {
                    self.consume();
                    let temp = self.consume();
                    let name = self.unwrap_expect(temp.value)?;
                    let base = Box::new(Expr {
                        ty: ExprType::Deref(Box::new(expr)),
                        file: self.current_file.clone(),
                        line: self.line,
                        col: self.col,
                    });
                    let expr_ty = ExprType::StructMember { base, name: name };
                    expr = Expr {
                        ty: expr_ty,
                        file: self.current_file.clone(),
                        line: self.line,
                        col: self.col,
                    };
                }

                TokenType::Less => {
                    if self.is_generic_call_lookahead() {
                        expr = self.parse_generic_call(expr)?;
                    } else {
                        break;
                    }
                }

                TokenType::OpenParen => {
                    expr = self.parse_call(expr)?;
                }

                TokenType::Colon => {
                    self.expect(TokenType::Colon);
                    self.expect(TokenType::Colon);
                    let value_name = self.consume().value.unwrap();
                    let mut variant_expr: Vec<EnumExprField> = Vec::new();
                    if self.peek(0).token == TokenType::OpenParen {
                        self.expect(TokenType::OpenParen);
                        while self.peek(0).token != TokenType::CloseParen {
                            let res = self.parse_enum_expr_field()?;
                            variant_expr.push(res);
                        }
                        self.expect(TokenType::CloseParen);
                    }
                    match &expr.ty {
                        ExprType::Variable(name) => {
                            let expr_ty = ExprType::GetEnum {
                                base: name.to_string(),
                                variant: value_name,
                                value: variant_expr,
                            };

                            expr = Expr {
                                ty: expr_ty,
                                file: self.current_file.clone(),
                                line: self.line,
                                col: self.col,
                            }
                        }
                        _ => self::panic!("really strange syntax error"),
                    }
                }
                _ => {
                    let Some(tok_val) = self.peek(0).value.clone() else {
                        break;
                    };

                    let Some(candidates) = self.postfix_macro_table.get(&tok_val).cloned() else {
                        break;
                    };

                    let mut matched_expr = None;
                    for mac in candidates {
                        let Some(MacroPattern::Capture { name, .. }) = mac.pattern.first() else {
                            continue;
                        };

                        let checkpoint = self.pos;
                        let mut bindings = HashMap::new();
                        bindings.insert(name.clone(), CapturedValue::Expr(expr.clone()));

                        if self.match_macro_pattern(&mac.pattern[1..], &mut bindings) {
                            matched_expr = Some(self.expand_macro_expr(&mac.code, &bindings)?);
                            break;
                        }

                        self.pos = checkpoint;
                    }

                    if let Some(new_expr) = matched_expr {
                        expr = new_expr;
                    } else {
                        break;
                    }
                }
            }
        }
        Some(expr)
    }

    fn parse_call(&mut self, expr: Expr) -> Option<Expr> {
        self.expect(TokenType::OpenParen);
        let mut args: Vec<Expr> = Vec::new();
        if self.peek(0).token != TokenType::CloseParen {
            loop {
                args.push(self.parse_expr()?);
                if self.peek(0).token == TokenType::CloseParen {
                    break;
                }
                if self.peek(0).token != TokenType::Coma
                    && self.peek(0).token != TokenType::CloseParen
                {
                    // if user forgot to close ) in call we give him better error
                    // than a missing coma
                    break;
                } else {
                    self.expect(TokenType::Coma);
                }
            }
        }
        self.expect(TokenType::CloseParen);
        let expr_ty = ExprType::Call {
            generics: Vec::new(),
            name: self.expr_to_ident(expr),
            args,
        };
        Some(Expr {
            ty: expr_ty,
            file: self.current_file.clone(),
            line: self.line,
            col: self.col,
        })
    }

    pub fn parse_expr(&mut self) -> Option<Expr> {
        self.parse_binary(0)
    }

    fn parse_binary(&mut self, min_prec: u8) -> Option<Expr> {
        let mut left = self.parse_unary()?;
        if self.peek(0).token == TokenType::Semi {
            return Some(left);
        }
        loop {
            let op = match is_bin_op(self.peek(0).token) {
                Some(op) => op,
                None => break,
            };

            let prec = precedence(&op);

            if prec < min_prec {
                break;
            }

            self.consume();

            let right = self.parse_binary(prec + 1)?;

            let bin_ty = ExprType::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };

            left = Expr {
                ty: bin_ty,
                file: self.current_file.clone(),
                line: self.line,
                col: self.col,
            };
        }

        Some(left)
    }
}
