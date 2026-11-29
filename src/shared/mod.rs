use core::panic;
use std::{collections::HashMap, dbg, env, format, matches, path::PathBuf};

use crate::{
    Ir::{
        expr::{BinOp, Expr, ExprType},
        stmt::{LValue, MacroDelimiter, MacroSpecifiers, Type},
    },
    tokenizer::TokenType,
};

pub fn substitute_type(ty: &Type, params: &Vec<String>, args: &Vec<Type>) -> Type {
    match ty {
        Type::GenericType(name) => {
            if let Some(pos) = params.iter().position(|p| p == name) {
                args[pos].clone()
            } else {
                ty.clone()
            }
        }
        Type::Pointer(inner) => Type::Pointer(Box::new(substitute_type(inner, params, args))),
        Type::Array(inner, size) => {
            Type::Array(Box::new(substitute_type(inner, params, args)), *size)
        }
        Type::GenericInst(name, inner_args) => {
            let new_args = inner_args
                .iter()
                .map(|a| substitute_type(a, params, args))
                .collect();
            Type::GenericInst(name.clone(), new_args)
        }
        _ => ty.clone(),
    }
}

pub fn align16(n: usize) -> usize {
    (n + 15) & !15
}

pub fn type_name(ty: &Type) -> String {
    match ty {
        Type::Primitive(token) => match token {
            TokenType::I32 => "i32".to_string(),
            TokenType::I64 => "i64".to_string(),
            TokenType::I8 => "i8".to_string(),
            TokenType::I16 => "i16".to_string(),
            TokenType::U32 => "u32".to_string(),
            TokenType::U64 => "u64".to_string(),
            TokenType::U8 => "u8".to_string(),
            TokenType::U16 => "u16".to_string(),
            TokenType::Void => "void".to_string(),
            _ => format!("{:?}", token),
        },
        Type::Pointer(inner) => format!("{}__ptr", type_name(inner)),
        Type::Array(inner, size) => format!("{}__arr__{}", type_name(inner), size),
        Type::Struct(name) => name.clone(),
        Type::Enum(name, _) => name.clone(),
        Type::Named(name) => name.clone(),
        Type::GenericType(name) => name.clone(),
        Type::GenericInst(name, types) => {
            let type_args = types
                .iter()
                .map(|t| type_name(t))
                .collect::<Vec<_>>()
                .join("_");
            format!("{}__{}", name, type_args)
        }
        Type::Unknown | Type::MacroPlaceholder(_) => "unknown".to_string(),
    }
}

pub fn to_base_reg(reg: &str) -> &str {
    match reg {
        "eax" | "ax" | "al" => "rax",
        "ebx" | "bx" | "bl" => "rbx",
        "ecx" | "cx" | "cl" => "rcx",
        "edx" | "dx" | "dl" => "rdx",
        "esi" | "si" | "sil" => "rsi",
        "edi" | "di" | "dil" => "rdi",
        _ => reg,
    }
}

pub fn arg_pos(pos: usize, ty: &Type) -> String {
    let size = match ty {
        Type::Primitive(token) => match token {
            TokenType::I8 => 1,
            TokenType::I16 => 2,
            TokenType::I32 => 4,
            TokenType::I64 => 8,
            _ => panic!("unsupported primitive type in arg_pos: {:?}", token),
        },
        Type::Unknown
        | Type::GenericType(_)
        | Type::GenericInst(..)
        | Type::MacroPlaceholder(_) => {
            panic!("unkown type: {:?}", ty)
        }
        Type::Pointer(_)
        | Type::Array(_, _)
        | Type::Struct(_)
        | Type::Enum(..)
        | Type::Named(..) => 8,
    };

    match (pos, size) {
        (0, 8) => "rdi",
        (0, 4) => "edi",
        (0, 2) => "di",
        (0, 1) => "dil",
        (1, 8) => "rsi",
        (1, 4) => "esi",
        (1, 2) => "si",
        (1, 1) => "sil",
        (2, 8) => "rdx",
        (2, 4) => "edx",
        (2, 2) => "dx",
        (2, 1) => "dl",
        (3, 8) => "rcx",
        (3, 4) => "ecx",
        (3, 2) => "cx",
        (3, 1) => "cl",
        (4, 8) => "r8",
        (4, 4) => "r8d",
        (4, 2) => "r8w",
        (4, 1) => "r8b",
        (5, 8) => "r9",
        (5, 4) => "r9d",
        (5, 2) => "r9w",
        (5, 1) => "r9b",
        (6, 8) => "r10",
        (6, 4) => "r10d",
        (6, 2) => "r10w",
        (6, 1) => "r10b",
        (7, 8) => "r11",
        (7, 4) => "r11d",
        (7, 2) => "r11w",
        (7, 1) => "r11b",
        _ => panic!("arg_pos: unsupported pos={} size={}", pos, size),
    }
    .to_string()
}

pub fn lvalue_root(lvalue: &LValue) -> String {
    match lvalue {
        LValue::Variable(name) => name.clone(),
        LValue::Field { base, .. } => lvalue_root(base),
        LValue::Deref(inner) => lvalue_root(inner),
        LValue::Index { base, .. } => lvalue_root(base),
    }
}

pub fn is_numeric(ty: &Type) -> bool {
    numeric_rank(ty).is_some()
}

pub fn is_number(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Primitive(TokenType::I8)
            | Type::Primitive(TokenType::I16)
            | Type::Primitive(TokenType::I32)
            | Type::Primitive(TokenType::I64)
            | Type::Primitive(TokenType::U8)
            | Type::Primitive(TokenType::U16)
            | Type::Primitive(TokenType::U32)
            | Type::Primitive(TokenType::U64)
    )
}

pub fn coerce_numeric(a: &Type, b: &Type) -> Type {
    let a_info = numeric_rank(a).unwrap_or((0, true));
    let b_info = numeric_rank(b).unwrap_or((0, true));

    let (a_rank, a_is_signed) = a_info;
    let (b_rank, b_is_signed) = b_info;

    if a_rank > b_rank {
        a.clone()
    } else if b_rank > a_rank {
        b.clone()
    } else {
        if !a_is_signed {
            a.clone()
        } else if !b_is_signed {
            b.clone()
        } else {
            a.clone()
        }
    }
}

pub fn numeric_rank(ty: &Type) -> Option<(u8, bool)> {
    // (rank, is_signed)
    match ty {
        Type::Primitive(TokenType::I8) => Some((1, true)),
        Type::Primitive(TokenType::I16) => Some((2, true)),
        Type::Primitive(TokenType::I32) => Some((3, true)),
        Type::Primitive(TokenType::I64) => Some((4, true)),
        Type::Primitive(TokenType::U8) => Some((1, false)),
        Type::Primitive(TokenType::U16) => Some((2, false)),
        Type::Primitive(TokenType::U32) => Some((3, false)),
        Type::Primitive(TokenType::U64) => Some((4, false)),
        _ => None,
    }
}

pub fn check_types(left: &Type, right: &Type) -> bool {
    // 1. Strict equality (This handles i32 == i32 automatically)
    if left == right {
        return true;
    }

    // 2. Generics bypass
    if matches!(left, Type::GenericType(_)) || matches!(right, Type::GenericType(_)) {
        return true;
    }

    // 3. char array compatible with char* (u8[] <-> u8*)
    match (left, right) {
        // u8[] <-> u8*
        (Type::Pointer(ptr_elem), Type::Array(arr_elem, _))
        | (Type::Array(arr_elem, _), Type::Pointer(ptr_elem)) => {
            if ptr_elem == arr_elem {
                return true;
            }
        }

        (Type::Pointer(p1), Type::Pointer(p2)) => {
            if let Type::Array(arr_elem, _) = &**p1 {
                if arr_elem == p2 {
                    return true;
                }
            }
            if let Type::Array(arr_elem, _) = &**p2 {
                if arr_elem == p1 {
                    return true;
                }
            }
        }
        _ => {}
    }

    // 4. Allow variants without data to cast to other data types
    // Example Option::None can cast to any Option__i64, Option__i32, etc...
    if let (Type::Enum(l_name, _), Type::Enum(r_name, _)) = (left, right) {
        let right_is_base = !r_name.contains("__");
        let left_matches_base = l_name.starts_with(&format!("{}__", r_name));

        if right_is_base && left_matches_base {
            return true;
        }

        let left_is_base = !l_name.contains("__");
        let right_matches_base = r_name.starts_with(&format!("{}__", l_name));

        if left_is_base && right_matches_base {
            return true;
        }
    }

    // 5. void* compatible with any pointer
    let is_void_ptr = |t: &Type| *t == Type::Pointer(Box::new(Type::Primitive(TokenType::Void)));
    if is_void_ptr(left) && matches!(right, Type::Pointer(_)) {
        return true;
    }
    if is_void_ptr(right) && matches!(left, Type::Pointer(_)) {
        return true;
    }

    // 6. The variant should be deleted i think
    if let (Type::Enum(l_name, _l_variant), Type::Enum(r_name, _r_variant)) = (left, right) {
        if l_name == r_name {
            return true;
        }

        let right_is_base = !r_name.contains("__");
        let left_matches_base = l_name.starts_with(&format!("{}__", r_name));

        if right_is_base && left_matches_base {
            return true;
        }

        let left_is_base = !l_name.contains("__");
        let right_matches_base = r_name.starts_with(&format!("{}__", l_name));

        if left_is_base && right_matches_base {
            return true;
        }
    }

    // 7. match Named type to struct/enum
    match (left, right) {
        (Type::Named(l_name), Type::Enum(r_name, _))
        | (Type::Enum(l_name, _), Type::Named(r_name)) => {
            if l_name == r_name {
                return true;
            }
        }
        (Type::Named(l_name), Type::Struct(r_name))
        | (Type::Struct(l_name), Type::Named(r_name)) => {
            if l_name == r_name {
                return true;
            }
        }
        (Type::Named(l_name), Type::Named(r_name)) => {
            if l_name == r_name {
                return true;
            }
        }
        _ => {}
    }

    if let (Type::Pointer(l_inner), Type::Pointer(r_inner)) = (left, right) {
        if check_types(l_inner, r_inner) {
            return true;
        }
    }

    if let (Type::GenericInst(l_name, l_args), Type::GenericInst(r_name, r_args)) = (left, right) {
        if l_name == r_name && l_args.len() == r_args.len() {
            let mut all_match = true;
            for (l_arg, r_arg) in l_args.iter().zip(r_args.iter()) {
                if !check_types(l_arg, r_arg) {
                    all_match = false;
                    break;
                }
            }
            if all_match {
                return true;
            }
        }
    }

    false
}

pub fn aligned_size(total_size: usize, largest_align: usize) -> usize {
    (total_size + largest_align - 1) & !(largest_align - 1)
}

pub fn is_unsigned(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Primitive(TokenType::U8)
            | Type::Primitive(TokenType::U16)
            | Type::Primitive(TokenType::U32)
            | Type::Primitive(TokenType::U64)
    )
}

pub fn same_signedness(l: &Type, r: &Type) -> bool {
    match (numeric_rank(l), numeric_rank(r)) {
        (Some((_, l_signed)), Some((_, r_signed))) => l_signed == r_signed,
        _ => true,
    }
}

pub fn build_generic_map(
    generic_names: &Vec<String>,
    concrete_types: &Vec<Type>,
) -> HashMap<String, Type> {
    if generic_names.len() > concrete_types.len() {
        dbg!(generic_names);
        dbg!(concrete_types);
        panic!(
            "Generic argument mismatch: expected at least {} arguments, found {}",
            generic_names.len(),
            concrete_types.len()
        );
    }

    generic_names
        .iter()
        .cloned()
        .zip(concrete_types.iter().cloned())
        .collect()
}

pub fn transform_generic_name(name: &String, generics: &Vec<Type>, overload_pos: i64) -> String {
    let mut new_generics = Vec::new();
    for i in generics {
        match i {
            Type::GenericType(_name) => {}
            _ => new_generics.push(i),
        }
    }
    if generics.len() <= 0 {
        return if overload_pos < 0 {
            name.clone()
        } else {
            format!("{}__{}", name, overload_pos)
        };
    }

    if overload_pos <= 0 {
        // struct/enum path — unchanged, no overload disambiguation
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
    } else {
        // function path — append overload position for disambiguation
        let mangled = format!(
            "{}__{}__{}",
            name,
            generics
                .iter()
                .map(|t| type_name(t))
                .collect::<Vec<_>>()
                .join("_"),
            overload_pos
        );
        mangled
    }
}

pub fn transform_module_name(module_name: &[String]) -> String {
    module_name.join("__")
}

pub fn gen_module_func_name(module_name: &String, function_name: &String) -> String {
    format!("{}__{}", module_name, function_name)
}

pub fn check_module_name(current_module: &Option<String>, name: &String) -> String {
    if let Some(module_name) = current_module {
        gen_module_func_name(&module_name, name)
    } else {
        name.clone()
    }
}

pub fn check_nested_arg(args: &Vec<Expr>) -> bool {
    for i in args {
        match &i.ty {
            ExprType::Call {
                name: _,
                generics: _,
                args: _,
            } => return true,
            _ => {}
        }
    }
    false
}

pub fn can_start_expr(token: TokenType) -> bool {
    matches!(
        token,
        TokenType::Var
            | TokenType::Num
            | TokenType::HexNum
            | TokenType::OctalNum
            | TokenType::CompTimeFn
            | TokenType::CharValue
            | TokenType::String
            | TokenType::OpenParen
            | TokenType::Sub
            | TokenType::Not
            | TokenType::BitNot
            | TokenType::Address
            | TokenType::Mul
    )
}

pub fn precedence(op: &BinOp) -> u8 {
    match op {
        BinOp::Mul | BinOp::Div | BinOp::Mod => 10,
        BinOp::Add | BinOp::Sub => 8,
        BinOp::ShiftLeft | BinOp::ShiftRight => 7,
        BinOp::BitAnd => 6,
        BinOp::BitXor => 5,
        BinOp::BitOr => 4,
        BinOp::Lt | BinOp::Lte | BinOp::Gt | BinOp::Gte => 3,
        BinOp::Eq | BinOp::Neq => 3,
        BinOp::And => 2,
        BinOp::Or => 1,
    }
}

pub fn is_bin_op(ty: TokenType) -> Option<BinOp> {
    match ty {
        TokenType::Add => Some(BinOp::Add),
        TokenType::Sub => Some(BinOp::Sub),
        TokenType::Mul => Some(BinOp::Mul),
        TokenType::Div => Some(BinOp::Div),
        TokenType::AsertEq => Some(BinOp::Eq),
        TokenType::NotEq => Some(BinOp::Neq),
        TokenType::LessThan => Some(BinOp::Lte),
        TokenType::Less => Some(BinOp::Lt),
        TokenType::More => Some(BinOp::Gt),
        TokenType::MoreThan => Some(BinOp::Gte),
        TokenType::And => Some(BinOp::And),
        TokenType::Or => Some(BinOp::Or),
        TokenType::Remainder => Some(BinOp::Mod),
        TokenType::Address => Some(BinOp::BitAnd),
        TokenType::BitOr => Some(BinOp::BitOr),
        TokenType::BitXor => Some(BinOp::BitXor),
        TokenType::LeftShift => Some(BinOp::ShiftLeft),
        TokenType::RightShift => Some(BinOp::ShiftRight),
        _ => None,
    }
}

pub fn resolve_global_import(filename: &str) -> Option<PathBuf> {
    let mut search_paths: Vec<PathBuf> = Vec::new();

    if let Ok(env_path) = env::var("VMM_LIB_PATH") {
        search_paths.push(PathBuf::from(env_path));
    }

    if let Some(home_dir) = env::var_os("HOME") {
        let mut home_path = PathBuf::from(home_dir);
        home_path.push(".vmm");
        home_path.push("lib");
        search_paths.push(home_path);
    }

    search_paths.push(PathBuf::from("/usr/local/lib/vmm/"));

    for mut path in search_paths {
        path.push(filename);
        if path.exists() {
            return Some(path.canonicalize().unwrap());
        }
    }

    None
}

pub fn macro_name_to_type(macro_ty_name: &String) -> Option<MacroSpecifiers> {
    match macro_ty_name.as_str() {
        "expr" => Some(MacroSpecifiers::Expr),
        "ident" => Some(MacroSpecifiers::Ident),
        "literal" => Some(MacroSpecifiers::Literal),
        "ty" => Some(MacroSpecifiers::Ty),
        "stmt" => Some(MacroSpecifiers::Stmt),
        _ => None,
    }
}

pub fn get_macro_delimiter(value: &str) -> Option<MacroDelimiter> {
    match value {
        "(" => Some(MacroDelimiter::Parenthesis),
        "[" => Some(MacroDelimiter::Bracket),
        "{" => Some(MacroDelimiter::Brace),
        _ => None,
    }
}

pub fn macro_delimiter_tokens(delimiter: &MacroDelimiter) -> (&'static str, &'static str) {
    match delimiter {
        MacroDelimiter::Parenthesis => ("(", ")"),
        MacroDelimiter::Bracket => ("[", "]"),
        MacroDelimiter::Brace => ("{", "}"),
    }
}

pub fn collect_expr_vars(expr: &Expr, out: &mut Vec<String>) {
    match &expr.ty {
        ExprType::Variable(name) => out.push(name.clone()),
        ExprType::Binary { left, right, .. } => {
            collect_expr_vars(left, out);
            collect_expr_vars(right, out);
        }
        ExprType::Unary { expr: inner, .. }
        | ExprType::Deref(inner)
        | ExprType::Cast { expr: inner, .. } => collect_expr_vars(inner, out),
        ExprType::Call { args, .. } => args.iter().for_each(|a| collect_expr_vars(a, out)),
        ExprType::StructMember { base, .. } => collect_expr_vars(base, out),
        ExprType::Index { base, index } => {
            collect_expr_vars(base, out);
            collect_expr_vars(index, out);
        }
        _ => {}
    }
}
