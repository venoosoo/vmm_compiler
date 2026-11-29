use std::collections::HashMap;

use super::*;

use crate::{
    Ir::{
        Stmt,
        expr::Expr,
        r#gen::StructData,
        sem_analysis::{Analyzer, SemanticError},
        stmt::{Declaration, LValue, StructDef, Type},
    },
    shared::lvalue_root,
    tokenizer::TokenType,
};

impl<'a> Analyzer<'a> {
    pub fn check_block(&mut self, data: &'a Vec<Stmt>) -> Option<()> {
        self.scopes.borrow_mut().push(HashMap::new());
        for i in data.iter() {
            self.check_stmt(i);
        }
        self.scopes.borrow_mut().pop();
        return None;
    }

    pub fn check_declaration(&mut self, data: &'a Declaration) -> Option<()> {
        let ty = self.ensure_monomorphized(&data.ty)?;
        if ty == Type::Primitive(TokenType::Void) {
            self.print_error(self.type_to_error(SemanticError::VoidVariable(data.name.clone())));
            return None;
        }
        if self.lookup(&data.name).is_some() {
            self.print_error(self.type_to_error(SemanticError::AlreadyDeclared(data.name.clone())));
        }
        self.add_var(data.name.clone(), data.ty.clone());
        if let Some(expr) = &data.initializer {
            let expr_ty = self.check_expr(expr, &ty)?;
            let expr_ty = self.generic_to_ty(&expr_ty, &self.generics.borrow());
            let expr_ty = self.ensure_monomorphized(&expr_ty)?;

            if !check_types(&ty, &expr_ty) {
                self.print_error(self.type_to_error(SemanticError::TypeMismatch {
                    expected: ty.clone(),
                    got: expr_ty.clone(),
                }));
            }
            if let (Type::Array(_, decl_size), Type::Array(_, init_size)) = (&ty, &expr_ty) {
                if init_size > decl_size {
                    self.print_error(self.type_to_error(SemanticError::ArrayTooLarge {
                        arr_name: data.name.clone(),
                        expected: *decl_size,
                        got: *init_size,
                    }));
                }
            }
        }
        return Some(());
    }

    fn field_ty_match(&mut self, ty: &Type, name: &String) -> Option<Type> {
        let ty = self.ensure_monomorphized(ty)?;
        match &ty {
            Type::Pointer(p_ty) => {
                let res = self.field_ty_match(p_ty, name);
                res
            }

            Type::Struct(struct_name) => self
                .structs
                .borrow()
                .get(struct_name)
                .and_then(|s| s.elements.get(name))
                .map(|f| f.ty.clone()),
            _ => None,
        }
    }

    pub fn lvalue_type(&mut self, lvalue: &LValue) -> Option<Type> {
        match lvalue {
            LValue::Variable(name) => self.lookup(name),
            LValue::Deref(inner) => {
                let inner_ty = self.lvalue_type(inner)?;
                match inner_ty {
                    Type::Pointer(ty) => Some(*ty),
                    _ => None,
                }
            }
            LValue::Field { base, name } => {
                let base_ty = self.lvalue_type(base)?;
                self.field_ty_match(&base_ty, name)
            }
            LValue::Index { base, .. } => {
                let base_ty = self.lvalue_type(base)?;
                match base_ty {
                    Type::Array(elem_ty, _) => Some(*elem_ty),
                    Type::Pointer(elem_ty) => Some(*elem_ty),
                    _ => None,
                }
            }
        }
    }

    pub fn check_assignment(&mut self, target: &LValue, value: &'a Expr) -> Option<()> {
        let var_name = lvalue_root(target);
        if self.lookup(&var_name).is_none() {
            self.print_error(self.type_to_error(SemanticError::UndeclaredVariable(var_name)));
            return None;
        }

        // use lvalue_type for actual type check
        let target_ty = self.lvalue_type(target)?;
        let expr_ty = self.check_expr(value, &target_ty)?;
        if !check_types(&target_ty, &expr_ty) {
            self.print_error(self.type_to_error(SemanticError::TypeMismatch {
                expected: target_ty,
                got: expr_ty,
            }));
        }
        return Some(());
    }

    pub fn check_if(
        &mut self,
        condition: &'a Expr,
        if_block: &'a Box<Stmt>,
        else_block: &'a Option<Box<Stmt>>,
    ) -> Option<()> {
        let _expr_ty = self.check_expr(condition, &Type::Primitive(TokenType::I64));
        self.check_stmt(if_block);
        if let Some(else_data) = &else_block {
            self.check_stmt(else_data);
        }
        return None;
    }

    pub fn check_while(&mut self, condition: &'a Expr, body: &'a Box<Stmt>) -> Option<()> {
        let _expr_ty = self.check_expr(condition, &Type::Primitive(TokenType::I64));
        self.break_stack.push("1".to_string());
        self.contniue_stack.push("1".to_string());
        self.check_stmt(body);
        self.break_stack.pop();
        self.contniue_stack.pop();
        return None;
    }

    pub fn check_for(
        &mut self,
        data: (
            &'a Option<Box<Stmt>>,
            &'a Option<Expr>,
            &'a Option<Box<Stmt>>,
            &'a Box<Stmt>,
        ),
    ) -> Option<()> {
        let (init, condition, update, body) = data;
        self.scopes.borrow_mut().push(HashMap::new());
        if let Some(init_data) = init {
            self.check_stmt(init_data);
        }
        if let Some(condition_data) = condition {
            self.check_expr(condition_data, &Type::Primitive(TokenType::I64));
        }
        if let Some(update_data) = update {
            self.check_stmt(update_data);
        }
        // doesnt matter what we push it wouldnt be used anyway
        // we only want to check if the break or continue inside loop
        self.break_stack.push("1".to_string());
        self.contniue_stack.push("1".to_string());
        self.check_stmt(body);
        self.break_stack.pop();
        self.contniue_stack.pop();
        self.scopes.borrow_mut().pop();
        return None;
    }

    pub fn check_ret(&mut self, expr: &'a Option<Expr>) -> Option<()> {
        let mut expr_ty = Type::Primitive(TokenType::Void);
        if let Some(expr) = expr {
            expr_ty = self.check_expr(expr, &self.current_ret_type.clone())?;

            expr_ty = self.ensure_monomorphized(&expr_ty)?;
        }

        if !check_types(&self.current_ret_type, &expr_ty) {
            self.print_error(self.type_to_error(SemanticError::ReturnTypeMismatch {
                expected: self.current_ret_type.clone(),
                got: expr_ty.clone(),
            }));
        }
        return Some(());
    }

    pub fn check_init_func(
        &mut self,
        data: (
            &String,
            &Vec<Declaration>,
            &Type,
            &'a Box<Stmt>,
            &HashMap<String, Type>,
        ),
    ) -> Option<()> {
        let (_name, args, ret_type, body, _generic_types) = data;

        // save outer scopes FIRST before adding any args
        let saved_scopes = std::mem::replace(&mut self.scopes, RefCell::new(vec![HashMap::new()]));

        self.scopes.borrow_mut().push(HashMap::new());

        for arg in args.iter() {
            let ty = self.ensure_monomorphized(&arg.ty)?;
            let mut scopes = self.scopes.borrow_mut();
            let map = scopes.last_mut().unwrap();
            map.insert(arg.name.clone(), ty);
        }
        self.current_ret_type = self.ensure_monomorphized(&ret_type.clone())?;
        self.check_stmt(body);
        // restore outer scopes
        self.scopes = saved_scopes;
        return Some(());
    }

    pub fn check_extern_fn(&mut self, data: &'a Box<Stmt>) -> Option<()> {
        match &data.ty {
            StmtType::InitFunc {
                name,
                generic_types,
                args,
                ret_type,
                data,
            } => {
                self.check_init_func((name, args, ret_type, data, generic_types));
            }
            _ => unreachable!(),
        }
        None
    }

    pub fn check_struct_init(&mut self, data: &StructDef) -> Option<()> {
        if self.lookup(&data.name).is_some() {
            self.print_error(self.type_to_error(SemanticError::AlreadyDeclared(data.name.clone())));
            return None;
        } else {
            let mut elements = IndexMap::new();
            for field in &data.fields {
                elements.insert(field.name.clone(), field.clone());
            }

            let size = self.compute_struct_size(&data.fields)?;

            let struct_data = StructData {
                name: data.name.clone(),
                generic_type: Vec::new(),
                elements,
                size,
            };
            self.structs
                .borrow_mut()
                .insert(data.name.clone(), struct_data);
            return Some(());
        }
    }

    fn check_break(&self) -> Option<()> {
        if self.break_stack.is_empty() {
            self.print_error(self.type_to_error(SemanticError::BreakOutsideOfLoop));
        }
        return None;
    }

    fn check_contniue(&self) -> Option<()> {
        if self.break_stack.is_empty() {
            self.print_error(self.type_to_error(SemanticError::ContinueOutsideOfLoop));
        }
        return None;
    }

    pub fn check_module(&mut self, name: &String, code: &'a Box<Stmt>) -> Option<()> {
        self.current_module = Some(name.clone());
        self.check_stmt(code);
        self.current_module = None;
        return None;
    }

    pub fn check_stmt(&mut self, stmt: &'a Stmt) -> Option<()> {
        self.line = stmt.line;
        self.current_file = stmt.file.clone();
        match &stmt.ty {
            StmtType::Module { name, code } => self.check_module(name, code),
            StmtType::Break => self.check_break(),
            StmtType::Continue => self.check_contniue(),
            StmtType::Block(data) => self.check_block(data),
            StmtType::Declaration(data) => self.check_declaration(data),
            StmtType::Assignment { target, value } => self.check_assignment(target, value),
            StmtType::ExprStmt(expr) => {
                self.check_expr(expr, &Type::Primitive(TokenType::I64));
                return None;
            }
            StmtType::MacroRepeat {
                body: _,
                repetition: _,
            } => None,
            StmtType::If {
                condition,
                if_block,
                else_block,
            } => self.check_if(condition, if_block, else_block),
            StmtType::While { condition, body } => self.check_while(condition, body),
            StmtType::For {
                init,
                condition,
                update,
                body,
            } => self.check_for((init, condition, update, body)),

            StmtType::Return(expr) => self.check_ret(expr),
            StmtType::AsmCode(_code) => None, // im not sure if there need for checking
            StmtType::InitFunc {
                name,
                args,
                ret_type,
                data,
                generic_types,
            } => self.check_init_func((name, args, ret_type, data, generic_types)),

            StmtType::InitStruct(struct_data) => self.check_struct_init(struct_data),
            StmtType::GlobalDecl(global) => {
                if let StmtType::Declaration(decl) = &global.ty {
                    self.global_vars.insert(decl.name.clone(), decl.ty.clone());
                } else {
                    self::panic!("global decl must be a declaration");
                }
                return None;
            }
            StmtType::ExternFn(stmt) => self.check_extern_fn(stmt),
            StmtType::GenericInitFunc {
                name: _,
                generic_types: _,
                args: _,
                ret_type: _,
                data: _,
            } => None,
            StmtType::Comptime(comptime) => self.check_comptime(comptime),
            StmtType::InitEnum { .. } => None,
        }
    }
}
