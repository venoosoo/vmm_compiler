use std::vec;

use crate::Ir::expr::{ComptimeFn, EnumExprField, ExprType, Lookup, MatchField, MatchLeftValue};
use crate::Ir::sem_analysis::SemanticError::{self};
use crate::Ir::stmt::Declaration;
use crate::shared::{build_generic_map, coerce_numeric, is_number, is_numeric, same_signedness};
use crate::{
    Ir::{
        expr::{BinOp, Expr, UnaryOp},
        sem_analysis::Analyzer,
        stmt::Type,
    },
    tokenizer::TokenType,
};

use super::*;

impl<'a> Lookup for Analyzer<'a> {
    fn look_var(&self, name: &String) -> Option<Type> {
        if self.structs.borrow().get(name).is_some() {
            return Some(Type::Struct(name.clone()));
        } else {
            let res = self.lookup(name);
            if res.is_none() {
                self.print_error(
                    self.type_to_error(SemanticError::UndeclaredVariable(name.clone())),
                );
            }
            return res;
        }
    }
    fn look_block(&self, result: &Expr) -> Option<Type> {
        result.get_type(self)
    }
    fn look_match(&self, expr: &Expr, variants: &Vec<MatchField>) -> Option<Type> {
        let mut variant_return_types: Vec<Type> = Vec::new();

        let expr_ty = expr.get_type(self)?;
        let expr_ty = self.ensure_monomorphized(&expr_ty)?;
        for variant in variants {
            if let StmtType::Block(variant_block) = &variant.right.ty {
                let Some(return_stmt) = variant_block.last() else {
                    continue;
                };

                match &return_stmt.ty {
                    StmtType::ExprStmt(last_expr_stmt) => {
                        self.scopes.borrow_mut().push(HashMap::new());

                        let result = (|| {
                            if let MatchLeftValue::Enum { base, value, args } = &variant.left
                                && base != "_"
                                && let Type::Enum(nice_name, _) = &expr_ty
                            {
                                let enum_scope = self.enums.borrow();
                                let enum_data = enum_scope.get(nice_name)?;
                                let enum_variant = enum_data.variants.get(value)?;

                                if args.len() != enum_variant.args.len() {
                                    return None;
                                }

                                for (i, arg) in args.iter().enumerate() {
                                    let arg_ty = enum_variant.args[i].ty.clone();

                                    self.scopes
                                        .borrow_mut()
                                        .last_mut()?
                                        .insert(arg.clone(), arg_ty);
                                }
                            }

                            for stmt in variant_block {
                                self.look_stmt(stmt)?;
                            }
                            last_expr_stmt.get_type(self)
                        })();

                        self.scopes.borrow_mut().pop();

                        variant_return_types.push(result?);
                    }

                    StmtType::Return(_) => {
                        continue;
                    }

                    _ => {}
                }
            }
        }

        let Some(first_ty) = variant_return_types.first() else {
            return Some(Type::Primitive(TokenType::Void));
        };

        for ty in variant_return_types.iter().skip(1) {
            if !check_types(first_ty, ty) {
                return None;
            }
        }

        Some(first_ty.clone())
    }
    fn look_comptime(&self, comp_time: &ComptimeFn) -> Option<Type> {
        match comp_time {
            ComptimeFn::SizeOf(_) => Some(Type::Primitive(TokenType::U64)),
            ComptimeFn::TargetOs => Some(Type::Pointer(Box::new(Type::Primitive(TokenType::U8)))),
        }
    }
    fn look_unary(&self, op: &UnaryOp, expr: &Box<Expr>) -> Option<Type> {
        match op {
            UnaryOp::BitNot => todo!(),
            UnaryOp::Neg => expr.get_type(self),
            UnaryOp::Not => Some(Type::Primitive(TokenType::U8)), // boolean
            UnaryOp::GetAddr => Some(Type::Pointer(Box::new(expr.get_type(self)?))),
        }
    }
    fn look_binary(&self, op: &BinOp, left: &Box<Expr>, right: &Box<Expr>) -> Option<Type> {
        let lty = left.get_type(self)?;
        let rty = right.get_type(self)?;

        match op {
            BinOp::Eq | BinOp::Neq | BinOp::Lt | BinOp::Lte | BinOp::Gt | BinOp::Gte => {
                Some(Type::Primitive(TokenType::I64))
            }
            _ => Some(coerce_numeric(&lty, &rty)),
        }
    }
    fn look_struct_init(&self, struct_name: &String) -> Option<Type> {
        if let Some(_struct_data) = self.structs.borrow().get(struct_name) {
            Some(Type::Struct(struct_name.clone()))
        } else {
            self.print_error(
                self.type_to_error(SemanticError::UndeclaredStruct(struct_name.to_string())),
            );
            None
        }
    }
    fn look_deref(&self, ptr_expr: &Box<Expr>) -> Option<Type> {
        match ptr_expr.get_type(self)? {
            Type::Pointer(inner) => Some(*inner),
            _ => {
                self.print_error(
                    self.type_to_error(SemanticError::DerefNonPointer(ptr_expr.get_type(self)?)),
                );
                None
            }
        }
    }
    fn look_addres_of(&self, var_expr: &Box<Expr>) -> Option<Type> {
        let ty = var_expr.get_type(self)?;
        Some(Type::Pointer(Box::new(ty)))
    }
    fn look_index(&self, base: &Box<Expr>, index: &Box<Expr>) -> Option<Type> {
        let base_ty = base.get_type(self)?;
        let idx_ty = index.get_type(self)?;
        if !is_numeric(&idx_ty) {
            self::panic!("Array index must be integer");
        }
        match base_ty {
            Type::Array(elem_ty, _) => Some(*elem_ty),
            Type::Pointer(elem_ty) => Some(*elem_ty),
            _ => self::panic!("Cannot index into non-array type"),
        }
    }
    fn look_struct_member(&self, base: &Box<Expr>, name: &String) -> Option<Type> {
        let base_ty = base.get_type(self)?;
        let base_ty = self.resolve_generic_inst(&base_ty);
        let struct_name = match &base_ty {
            Type::Struct(n) => n.clone(),
            Type::Pointer(inner) => match inner.as_ref() {
                Type::Struct(n) => n.clone(),
                _ => self::panic!("pointer to non-struct"),
            },
            _ => self::panic!("member access on non-struct {:?}", base_ty),
        };
        let struct_data = self.structs.borrow().get(&struct_name).cloned().unwrap();
        let field = struct_data.elements.get(name).cloned().unwrap_or_else(|| {
            self.print_error(self.type_to_error(SemanticError::UndeclaredField(
                struct_name.clone(),
                name.clone(),
            )));

            StructField {
                name: "error".to_string(),
                offset: 0,
                ty: Type::Unknown,
            }
        });
        Some(field.ty.clone())
    }
    fn look_call(&self, name: &String, args: &Vec<Expr>, generics: &Vec<Type>) -> Option<Type> {
        let func_name = name.clone();
        let vec_func_data: Vec<FuncData> = if generics.len() > 0 {
            let new_name = self.transform_generic_name(&func_name, generics);
            if let Some(existing) = self.functions.get(&new_name) {
                existing.clone()
            } else {
                let vec_func_data = self.get_function(&func_name)?;
                let (_overload_pos, func_data) =
                    self.find_overload(&vec_func_data, args, generics, name)?;
                let generic_map = build_generic_map(&func_data.generic, generics);
                {
                    *self.generics.borrow_mut() = generic_map.clone();
                }
                let new_args: Vec<Declaration> =
                    self.convert_generic_args(&func_data.args, generics, &generic_map)?;

                let ret_type: Type = match &func_data.return_type {
                    Type::GenericType(name) => {
                        let pos = func_data
                            .generic
                            .iter()
                            .position(|g| g == name)
                            .expect(&format!("non existing generic var: {}", name));
                        generics[pos].clone()
                    }
                    _ => func_data.return_type.clone(),
                };
                vec![FuncData {
                    args: new_args,
                    generic: Vec::new(),
                    current_module: func_data.current_module.clone(),
                    return_type: ret_type,
                }]
            }
        } else {
            let res = self.functions.get(&func_name);
            if res.is_some() {
                self.get_function(&func_name)?
            } else {
                let new_name = check_module_name(&self.current_module, &func_name);
                self.get_function(&new_name)?
            }
        };

        let (_overload_pos, func_data) =
            self.find_overload(&vec_func_data, args, generics, name)?;

        Some(func_data.return_type.clone())
    }

    fn look_array_init(&self, elements: &Vec<Expr>) -> Option<Type> {
        if elements.len() > 0 {
            return elements[0].get_type(self);
        } else {
            // idk how to do this better
            Some(Type::Unknown)
        }
    }

    fn look_get_enum(&self, base: &String, variant: &String) -> Option<Type> {
        Some(Type::Enum(base.clone(), Some(variant.clone())))
    }
}

impl<'a> Analyzer<'a> {
    fn check_num(&mut self, _num: &i64, expected_ty: &Type) -> Option<Type> {
        match expected_ty {
            Type::Primitive(_) => Some(expected_ty.clone()),
            _ => Some(Type::Primitive(TokenType::I32)),
        }
    }

    fn check_var(&mut self, var: &String) -> Option<Type> {
        let var_data = self.lookup(var);
        if let Some(var) = var_data {
            Some(var)
        } else {
            self.print_error(self.type_to_error(SemanticError::UndeclaredVariable(var.clone())));
            None
        }
    }

    pub fn resolve_generic_inst(&self, ty: &Type) -> Type {
        match ty {
            Type::GenericInst(_, _) => {
                let mangled = type_name(ty);
                if self.structs.borrow().contains_key(&mangled) {
                    Type::Struct(mangled)
                } else if self.enums.borrow().contains_key(&mangled) {
                    Type::Enum(mangled, None)
                } else {
                    self::panic!("GenericInst not yet monomorphized: {:?}", ty)
                }
            }
            Type::Pointer(inner) => Type::Pointer(Box::new(self.resolve_generic_inst(inner))),
            _ => ty.clone(),
        }
    }

    fn check_binary(
        &mut self,
        op: &BinOp,
        left: &'a Box<Expr>,
        right: &'a Box<Expr>,
        expected_ty: &Type,
    ) -> Option<Type> {
        let mut l_type = self.check_expr(left, expected_ty)?;

        let left_is_num_lit = matches!(left.ty, ExprType::Number(_));
        let right_is_num_lit = matches!(right.ty, ExprType::Number(_));

        let right_expected = if right_is_num_lit && is_number(&l_type) {
            l_type.clone()
        } else {
            expected_ty.clone()
        };

        let mut r_type = self.check_expr(right, &right_expected)?;

        let l_is_ptr = matches!(l_type, Type::Pointer(_));
        let r_is_ptr = matches!(r_type, Type::Pointer(_));

        if left_is_num_lit && is_number(&r_type) {
            if !r_is_ptr || matches!(op, BinOp::Eq | BinOp::Neq) {
                l_type = r_type.clone();
            }
        }

        if right_is_num_lit && is_number(&l_type) {
            if !l_is_ptr || matches!(op, BinOp::Eq | BinOp::Neq) {
                r_type = l_type.clone();
            }
        }

        let res = self.check_binary_types(op, l_type, r_type);
        match res {
            Ok(ty) => Some(ty),
            Err(err) => {
                self.print_error(err);
                None
            }
        }
    }

    fn check_unary(
        &mut self,
        op: &UnaryOp,
        expr: &'a Box<Expr>,
        expected_ty: &Type,
    ) -> Option<Type> {
        let mut expr_type = self.check_expr(expr, expected_ty)?;
        let valid = match op {
            UnaryOp::BitNot => todo!(),
            UnaryOp::Neg => is_number(&expr_type),
            UnaryOp::Not => is_numeric(&expr_type),
            UnaryOp::GetAddr => {
                expr_type = Type::Pointer(Box::new(expr_type));
                true
            } // fix later
        };
        if !valid {
            self.print_error(self.type_to_error(SemanticError::InvalidUnary {
                op: op.clone(),
                ty: expr_type.clone(),
            }));
            return Some(Type::Primitive(TokenType::I64));
        }

        Some(expr_type)
    }

    pub fn check_binary_types(&mut self, op: &BinOp, l: Type, r: Type) -> Result<Type, Error> {
        // shared signedness error
        macro_rules! sign_err {
            () => {
                return Err(self.type_to_error(SemanticError::InvalidBinary {
                    op: op.clone(),
                    left: l.clone(),
                    right: r.clone(),
                }))
            };
        }

        match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                if matches!(op, BinOp::Add | BinOp::Sub) {
                    if matches!(&l, Type::Pointer(_)) && is_number(&r) {
                        return Ok(l);
                    }
                    if matches!(&r, Type::Pointer(_)) && is_number(&l) {
                        return Ok(r);
                    }
                }

                if !is_number(&l) || !is_number(&r) {
                    return Err(self.type_to_error(SemanticError::InvalidBinary {
                        op: op.clone(),
                        left: l,
                        right: r,
                    }));
                }

                if !same_signedness(&l, &r) {
                    sign_err!();
                }

                Ok(coerce_numeric(&l, &r))
            }

            BinOp::Mod => {
                if !is_number(&l) || !is_number(&r) {
                    return Err(self.type_to_error(SemanticError::InvalidBinary {
                        op: op.clone(),
                        left: l,
                        right: r,
                    }));
                }
                if !same_signedness(&l, &r) {
                    sign_err!();
                }
                Ok(coerce_numeric(&l, &r))
            }

            BinOp::Lt | BinOp::Lte | BinOp::Gt | BinOp::Gte => {
                if !is_numeric(&l) || !is_numeric(&r) {
                    return Err(self.type_to_error(SemanticError::InvalidBinary {
                        op: op.clone(),
                        left: l,
                        right: r,
                    }));
                }
                if !same_signedness(&l, &r) {
                    sign_err!();
                }
                Ok(Type::Primitive(TokenType::I32))
            }

            BinOp::Eq | BinOp::Neq => {
                let compatible = (is_numeric(&l) && is_numeric(&r))
                    || l == r
                    || matches!((&l, &r), (Type::Pointer(_), Type::Pointer(_)));
                if !compatible {
                    return Err(self.type_to_error(SemanticError::InvalidBinary {
                        op: op.clone(),
                        left: l,
                        right: r,
                    }));
                }
                if is_numeric(&l) && is_numeric(&r) && !same_signedness(&l, &r) {
                    sign_err!();
                }
                Ok(Type::Primitive(TokenType::I32))
            }

            BinOp::And | BinOp::Or => {
                if !is_numeric(&l) || !is_numeric(&r) {
                    return Err(self.type_to_error(SemanticError::InvalidBinary {
                        op: op.clone(),
                        left: l,
                        right: r,
                    }));
                }
                if !same_signedness(&l, &r) {
                    sign_err!();
                }
                Ok(Type::Primitive(TokenType::I32))
            }

            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => {
                if !is_number(&l) || !is_number(&r) {
                    return Err(self.type_to_error(SemanticError::InvalidBinary {
                        op: op.clone(),
                        left: l,
                        right: r,
                    }));
                }
                if !same_signedness(&l, &r) {
                    sign_err!();
                }
                Ok(coerce_numeric(&l, &r))
            }

            BinOp::ShiftLeft | BinOp::ShiftRight => {
                if !is_number(&l) || !is_number(&r) {
                    return Err(self.type_to_error(SemanticError::InvalidBinary {
                        op: op.clone(),
                        left: l,
                        right: r,
                    }));
                }
                // shift amount can be any integer width but must match signedness
                if !same_signedness(&l, &r) {
                    sign_err!();
                }
                Ok(l)
            }
        }
    }

    pub fn transform_generic_name(&self, name: &String, generics: &Vec<Type>) -> String {
        let mut new_generics = Vec::new();
        for i in generics {
            match i {
                Type::GenericType(_name) => {}
                _ => new_generics.push(i),
            }
        }
        let mangled = format!(
            "{}__{}",
            name,
            generics
                .iter()
                .map(|t| type_name(t))
                .collect::<Vec<_>>()
                .join("_")
        );
        mangled
    }

    fn resolve_type_with_map(
        &self,
        ty: &Type,
        generic_map: &HashMap<String, Type>,
    ) -> Option<Type> {
        match ty {
            Type::GenericInst(name, inner_types) => {
                let resolved_inner = inner_types
                    .iter()
                    .map(|t| self.resolve_type_with_map(t, generic_map))
                    .collect::<Option<Vec<_>>>()?;

                let normal_name = self.transform_generic_name(name, &resolved_inner);

                if self.structs.borrow().contains_key(&normal_name) {
                    Some(Type::Struct(normal_name))
                } else if self.enums.borrow().contains_key(&normal_name) {
                    Some(Type::Enum(normal_name, None))
                } else {
                    self.ensure_monomorphized(ty)
                }
            }
            Type::GenericType(name) => generic_map.get(name).cloned(),
            Type::Pointer(inner) => Some(Type::Pointer(Box::new(
                self.resolve_type_with_map(inner, generic_map)?,
            ))),
            Type::Array(inner, size) => Some(Type::Array(
                Box::new(self.resolve_type_with_map(inner, generic_map)?),
                *size,
            )),
            _ => Some(ty.clone()),
        }
    }

    fn convert_generic_arg(
        &self,
        arg: &Declaration,
        arg_ty: &Type,
        _generics: &Vec<Type>,
        _index: usize,
        generic_map: &HashMap<String, Type>,
    ) -> Option<Declaration> {
        Some(Declaration {
            name: arg.name.clone(),
            ty: self.resolve_type_with_map(arg_ty, generic_map)?,
            initializer: arg.initializer.clone(),
        })
    }

    fn convert_generic_args(
        &self,
        args: &Vec<Declaration>,
        generics: &Vec<Type>,
        generic_map: &HashMap<String, Type>,
    ) -> Option<Vec<Declaration>> {
        args.iter()
            .enumerate()
            .map(|(index, arg)| {
                self.convert_generic_arg(arg, &arg.ty, generics, index, generic_map)
            })
            .collect::<Option<Vec<_>>>()
    }

    pub fn resolve_function_name(&self, name: &str) -> Option<String> {
        if let Some(module) = &self.current_module {
            let qualified = format!("{module}__{name}");
            if self.functions.contains_key(&qualified) {
                return Some(qualified);
            }
        }
        if self.functions.contains_key(name) {
            return Some(name.to_string());
        }
        self.print_error(self.type_to_error(SemanticError::UndeclaredFunction(name.to_string())));
        None
    }

    fn check_call(
        &mut self,
        name: &String,
        args: &'a Vec<Expr>,
        _expected_ty: &Type,
        generics: &Vec<Type>,
    ) -> Option<Type> {
        let name = &self.resolve_function_name(name)?;
        let (func_data, _func_index) = self.resolve_call(name, args, generics)?;
        for (_index, _expr) in args.iter().enumerate() {
            if args.len() != func_data.args.len() {
                self.print_error(self.type_to_error(SemanticError::FunctionArgsMismatch {
                    func_name: name.clone(),
                    expected: func_data.args.len(),
                    got: args.len(),
                }));
                return None;
            }

            let map = self.build_generic_map(&func_data.generic, &generics)?;

            for (index, expr) in args.iter().enumerate() {
                let expr_ty = expr.get_type(self)?;
                self.check_expr(expr, &expr_ty);

                let param_ty = &func_data.args[index].ty;
                match self.arg_matches_param(expr, param_ty, &map)? {
                    Ok(()) => {}
                    Err((expected, got)) => {
                        self.print_error(self.type_to_error(SemanticError::FuncArgTypeMismatch {
                            index,
                            expected,
                            got,
                        }));
                    }
                }
            }
        }
        self.check_generic_count(generics.len(), func_data.generic.len())?;
        for (index, generic) in func_data.generic.iter().enumerate() {
            self.generics
                .borrow_mut()
                .insert(generic.clone(), generics[index].clone());
        }
        let args = func_data.args.clone();
        let generic_map = self.generics.borrow().clone();
        let new_args = self.convert_generic_args(&args, generics, &generic_map)?;
        if func_data.generic.len() > 0 {
            let generic_data = self.generic_func.get(name).unwrap().clone();
            let name = self.transform_generic_name(name, generics);
            if self.functions.get(&name).is_none() {
                let mut return_ty;
                match generic_data.ty {
                    StmtType::GenericInitFunc {
                        generic_types,
                        args: _,
                        ret_type,
                        data: _,
                        ..
                    } => {
                        let _generic_data: HashMap<String, Type> = HashMap::new();
                        return_ty = substitute_type(&ret_type, &generic_types, generics);
                        return_ty = self.ensure_monomorphized(&return_ty)?;
                    }
                    _ => self::panic!("error"),
                };
                let res_func_data = FuncData {
                    args: new_args.clone(),
                    generic: Vec::new(),
                    current_module: func_data.current_module.clone(),
                    return_type: return_ty.clone(),
                };
                self.functions.insert(name.clone(), vec![res_func_data]);
                return Some(return_ty);
            } else {
                let data = self.functions.get(&name).unwrap();
                // TODO: do something here maybe
                return Some(data[0].return_type.clone());
            }
        }
        return Some(func_data.return_type);
    }

    fn check_struct_expr(
        &mut self,
        struct_name: &String,
        fields: &'a Vec<(String, Expr)>,
    ) -> Option<Type> {
        let struct_data = self
            .structs
            .borrow()
            .get(struct_name)
            .expect(&format!("no struct with name: {}", struct_name))
            .clone();
        if fields.len() != struct_data.elements.len() {
            self.print_error(self.type_to_error(SemanticError::StructCountMismatch {
                struct_name: struct_name.clone(),
                expected: struct_data.elements.len(),
                got: fields.len(),
            }));
        }
        for (arg_name, arg) in fields.iter() {
            let res = struct_data.elements.get(arg_name);
            if let Some(struct_arg) = res {
                let arg_type = if matches!(arg.ty, ExprType::Number(_)) {
                    self.check_expr(arg, &struct_arg.ty)?
                } else {
                    arg.get_type(self)?
                };
                if !check_types(&struct_arg.ty, &arg_type) {
                    self.print_error(self.type_to_error(SemanticError::StructTypeMismatch {
                        struct_name: struct_name.clone(),
                        expected: struct_arg.ty.clone(),
                        got: arg_type,
                    }));
                }
            } else {
                self.print_error(self.type_to_error(SemanticError::StructNameNotFound {
                    struct_name: struct_name.clone(),
                    got: arg_name.clone(),
                }));
            }
        }
        Some(Type::Struct(struct_name.to_string()))
    }

    fn check_struct_member(
        &mut self,
        base2: &'a Box<Expr>,
        name: &String,
        expected_ty: &Type,
    ) -> Option<Type> {
        let base = self.check_expr(base2, expected_ty)?;
        let base = self.ensure_monomorphized(&base)?;
        match base {
            Type::Struct(struct_name) => {
                let res = self.structs.borrow().get(&struct_name).cloned();
                if let Some(struct_data) = res {
                    let name_res = struct_data.elements.get(name);
                    if let Some(arg) = name_res {
                        return Some(arg.ty.clone());
                    } else {
                        self.print_error(self.type_to_error(SemanticError::StructNameNotFound {
                            struct_name,
                            got: name.clone(),
                        }));
                        None
                    }
                } else {
                    self.print_error(
                        self.type_to_error(SemanticError::UndeclaredStruct(struct_name)),
                    );
                    None
                }
            }
            _ => {
                self.print_error(self.type_to_error(SemanticError::NotAStruct(base.clone())));
                None
            }
        }
    }

    fn check_deref(&mut self, expr: &'a Box<Expr>, expected_ty: &Type) -> Option<Type> {
        let expr_ty = self.check_expr(expr, expected_ty)?;
        match expr_ty {
            Type::Pointer(ty) => {
                return Some(*ty.clone());
            }
            _ => {
                self.print_error(self.type_to_error(SemanticError::NotAPointer(expr_ty)));
                None
            }
        }
    }

    fn check_addres_of(&mut self, expr: &'a Box<Expr>, expected_ty: &Type) -> Option<Type> {
        let expr_ty = self.check_expr(expr, expected_ty)?;
        return Some(Type::Pointer(Box::new(expr_ty)));
    }

    fn check_index(
        &mut self,
        base: &'a Box<Expr>,
        index: &'a Box<Expr>,
        expected_ty: &Type,
    ) -> Option<Type> {
        let base_ty = self.check_expr(base, expected_ty)?;
        let index_ty = self.check_expr(index, expected_ty)?;

        if !is_numeric(&index_ty) {
            self.print_error(
                self.type_to_error(SemanticError::InvalidArrayIndex(index_ty.clone())),
            );
            return None;
        }

        match base_ty {
            Type::Array(arr_type, _size) => Some(*arr_type.clone()),
            Type::Pointer(ty) => Some(*ty),
            _ => {
                self.print_error(self.type_to_error(SemanticError::NonArrayIndex(base_ty.clone())));
                None
            }
        }
    }

    fn check_array_init(&mut self, elements: &'a Vec<Expr>, expected_ty: &Type) -> Option<Type> {
        if elements.is_empty() {
            self.print_error(self.type_to_error(SemanticError::EmptyArray));
            return None;
        }

        let first_ty = expected_ty;
        for elem in elements.iter().skip(1) {
            let elem_ty = self.check_expr(elem, expected_ty)?;
            if !check_types(&first_ty, &elem_ty) {
                self.print_error(self.type_to_error(SemanticError::TypeMismatch {
                    expected: first_ty.clone(),
                    got: elem_ty,
                }));
            }
        }

        Some(Type::Array(Box::new(first_ty.clone()), elements.len()))
    }

    fn check_size_of(&mut self, _expr: &Type) -> Type {
        Type::Primitive(TokenType::I64)
    }

    fn check_gen_enum(
        &mut self,
        base: &String,
        value: &Vec<EnumExprField>,
        variant: &String,
    ) -> Option<Type> {
        let enum_data = self
            .enums
            .borrow()
            .get(base)
            .cloned()
            .expect(&format!("no enums with name: {}\n{:?}", base, self.enums));

        let variant_data = enum_data
            .variants
            .get(variant)
            .expect(&format!("in struct: {} no variant {}", base, variant));

        for (index, arg) in variant_data.args.iter().enumerate() {
            let enum_field = &value[index];

            let expr_ty = enum_field.expr.get_type(self)?;
            let is_valid =
                check_types(&expr_ty, &arg.ty) || (is_number(&expr_ty) && is_number(&arg.ty));

            if !is_valid {
                dbg!(&expr_ty);
                dbg!(&enum_field.expr);
                dbg!(&arg);
                self::panic!("debil²")
            }
        }

        Some(Type::Enum(base.clone(), None))
    }

    fn check_cast(&mut self, expr: &Expr, ty: &Type) -> Option<Type> {
        if expr.get_type(self)? == *ty {
            self.print_error(self.type_to_error(SemanticError::CastError {
                before: expr.get_type(self)?,
                after: ty.clone(),
            }));
            Some(ty.clone())
        } else {
            Some(ty.clone())
        }
    }

    fn get_match_left_value_type(&self, lvalue: &MatchLeftValue) -> Option<Type> {
        match lvalue {
            MatchLeftValue::Enum {
                base,
                value: _,
                args: _,
            } => {
                return Some(Type::Enum(base.clone(), None));
            }
            MatchLeftValue::Expr { expr } => expr.get_type(self),
        }
    }

    pub fn check_match(&mut self, expr: &Expr, variants: &'a Vec<MatchField>) -> Option<()> {
        let raw_ty = expr.get_type(self)?;
        let raw_base_name = match &raw_ty {
            Type::Enum(name, _) => Some(name.clone()),
            Type::GenericInst(name, _) => Some(name.clone()),
            _ => None,
        };
        let expr_ty = self.ensure_monomorphized(&raw_ty)?;

        match expr_ty.clone() {
            Type::Enum(enum_base_name, _) => {
                let enum_data = self
                    .enums
                    .borrow()
                    .get(&enum_base_name)
                    .cloned()
                    .expect(&format!("Match on unknown enum: {}", enum_base_name));

                for var in variants {
                    if let MatchLeftValue::Enum {
                        base,
                        value: variant_name,
                        args,
                    } = &var.left
                    {
                        if base == "_" {
                            let _right = self.check_stmt(&var.right);
                            continue;
                        }
                        if base != "_"
                            && base != &enum_base_name
                            && *base != raw_base_name.clone().unwrap_or("".to_string())
                        {
                            self.print_error(self.type_to_error(
                                SemanticError::MatchTypeMismatch {
                                    expected: expr_ty.clone(),
                                    got: Type::Enum(base.clone(), None),
                                },
                            ));
                            continue;
                        }

                        let variant_data = enum_data.variants.get(variant_name).expect(&format!(
                            "Variant {} not found in enum {}",
                            variant_name, enum_base_name
                        ));

                        if args.len() != variant_data.args.len() {
                            self::panic!(
                                "Match arm for {}::{} expected {} arguments, but got {}",
                                base,
                                variant_name,
                                variant_data.args.len(),
                                args.len()
                            );
                        }

                        {
                            let mut scopes = self.scopes.borrow_mut();
                            scopes.push(HashMap::new());
                            let scope = scopes.last_mut().unwrap();
                            for (i, arg_name) in args.iter().enumerate() {
                                let expected_type = &variant_data.args[i].ty;
                                scope.insert(arg_name.clone(), expected_type.clone());
                            }
                        }

                        let _right = self.check_stmt(&var.right);

                        self.scopes.borrow_mut().pop();
                    } else {
                        self::panic!("Expected Enum match arm for Enum type");
                    }
                }
            }

            Type::Primitive(_) => {
                for var in variants {
                    let left_ty = self.get_match_left_value_type(&var.left)?;

                    self.scopes.borrow_mut().push(HashMap::new());
                    let _right = self.check_stmt(&var.right);
                    self.scopes.borrow_mut().pop();

                    if !check_types(&left_ty, &expr_ty) {
                        if let Type::Enum(name, _) = &left_ty {
                            if name == "_" {
                                continue;
                            }
                        }
                        if is_number(&left_ty) && is_number(&expr_ty) {
                            continue;
                        }

                        self.print_error(self.type_to_error(SemanticError::MatchTypeMismatch {
                            expected: expr_ty.clone(),
                            got: left_ty.clone(),
                        }));
                    }
                }
            }
            _ => {
                self.print_error(
                    self.type_to_error(SemanticError::MatchExprUnsuported(expr_ty.clone())),
                );
            }
        }
        Some(())
    }

    pub fn check_block_expr(&mut self, stmts: &'a Vec<Stmt>, result: &'a Expr) -> Option<Type> {
        self.scopes.borrow_mut().push(HashMap::new());

        for stmt in stmts {
            self.check_stmt(stmt);
        }

        let result_type = result.get_type(self);

        self.scopes.borrow_mut().pop();

        result_type
    }

    pub fn check_expr(&mut self, expr: &'a Expr, expected_ty: &Type) -> Option<Type> {
        match &expr.ty {
            ExprType::Number(num) => self.check_num(num, expected_ty),
            ExprType::Float(_num) => self::panic!("not implemented"),
            ExprType::Variable(var) => self.check_var(var),
            ExprType::Binary { op, left, right } => self.check_binary(op, left, right, expected_ty),
            ExprType::Unary { op, expr } => self.check_unary(op, expr, expected_ty),
            ExprType::Block { stmts, result } => self.check_block_expr(stmts, result),
            ExprType::Call {
                name,
                args,
                generics,
            } => {
                let ty = self.check_call(name, args, expected_ty, generics);
                return ty;
            }
            ExprType::Match {
                expr: match_expr,
                variants,
            } => {
                self.check_match(match_expr, variants);
                let ty = expr.get_type(self);
                return ty;
            }
            ExprType::StructInit {
                struct_name_ty,
                fields,
            } => self.check_struct_expr(struct_name_ty, fields),
            ExprType::StructMember { base, name } => {
                self.check_struct_member(base, name, expected_ty)
            }
            ExprType::Deref(expr) => self.check_deref(expr, expected_ty),
            ExprType::Index { base, index } => self.check_index(base, index, expected_ty),
            ExprType::ArrayInit { elements } => self.check_array_init(elements, expected_ty),
            ExprType::ComptimeFn(comp_time) => self.check_comp_time(comp_time),
            ExprType::String { str } => {
                return Some(Type::Array(
                    Box::new(Type::Primitive(TokenType::U8)),
                    str.len() + 1,
                ));
            }
            ExprType::GetEnum {
                base,
                value,
                variant,
            } => self.check_gen_enum(base, value, variant),
            ExprType::Cast { expr, ty } => self.check_cast(expr, ty),
        }
    }
}
