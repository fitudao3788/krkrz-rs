//! 命令の番号。原作のコンパイル済みスクリプトと共通。

macro_rules! opcodes {
    ($($name:ident)*) => {
        opcodes!(@ 0i32; $($name)*);
        /// 命令の名前。番号の順。
        pub const NAMES: &[&str] = &[$(stringify!($name)),*];
    };
    (@ $value:expr; $name:ident $($rest:ident)*) => {
        #[allow(dead_code)]
        pub const $name: i32 = $value;
        opcodes!(@ $value + 1; $($rest)*);
    };
    (@ $value:expr;) => {};
}

opcodes! {
    NOP CONST CP CL CCL TT TF CEQ CDEQ CLT CGT SETF SETNF LNOT NF JF JNF JMP
    INC INCPD INCPI INCP DEC DECPD DECPI DECP
    LOR LORPD LORPI LORP LAND LANDPD LANDPI LANDP
    BOR BORPD BORPI BORP BXOR BXORPD BXORPI BXORP BAND BANDPD BANDPI BANDP
    SAR SARPD SARPI SARP SAL SALPD SALPI SALP SR SRPD SRPI SRP
    ADD ADDPD ADDPI ADDP SUB SUBPD SUBPI SUBP MOD MODPD MODPI MODP
    DIV DIVPD DIVPI DIVP IDIV IDIVPD IDIVPI IDIVP MUL MULPD MULPI MULP
    BNOT TYPEOF TYPEOFD TYPEOFI EVAL EEXP CHKINS ASC CHR NUM CHS INV CHKINV
    INT REAL STR OCTET CALL CALLD CALLI NEW GPD SPD SPDE SPDEH GPI SPI SPIE
    GPDS SPDS GPIS SPIS SETP GETP DELD DELI SRV RET ENTRY EXTRY THROW CHGTHIS
    GLOBAL ADDCI REGMEMBER DEBUGGER
}
