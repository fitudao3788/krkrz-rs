//! 言語の機能ごとの動作の確認。

use krkrz_tjs2::{Str, Value, evaluate, execute, initialize};

/// `script` を実行してから、`expression` の値を文字列で返す。
fn run(script: &str, expression: &str) -> String {
    initialize();
    let source: Vec<u16> = script.encode_utf16().collect();
    execute(&source, "test.tjs", None).unwrap_or_else(|error| panic!("{error}"));
    evaluate(&Str::from(expression), "expression", None)
        .unwrap_or_else(|error| panic!("{error}"))
        .to_display()
}

fn value(expression: &str) -> String {
    run("", expression)
}

#[track_caller]
fn check(cases: &[(&str, &str)]) {
    for (expression, expected) in cases {
        assert_eq!(value(expression), *expected, "{expression}");
    }
}

#[test]
fn operators() {
    check(
        &[
            ("1 + 2 * 3", "7"),
            ("7 / 2", "3.5"),
            ("7 \\ 2", "3"),
            ("-7 % 3", "-1"),
            ("\"a\" + 1 + 2", "a12"),
            ("1 + \"2\"", "12"),
            ("\"3\" * \"4\"", "12"),
            ("1 << 4 | 3", "19"),
            ("-1 >>> 60", "15"),
            ("1 == \"1\"", "1"),
            ("1 === \"1\"", "0"),
            ("void == 0", "1"),
            ("void == \"\"", "1"),
            ("!\"0\"", "1"),
            ("!\"abc\"", "1"),
            ("0 || 5", "1"),
            ("1 ? 2 : 3", "2"),
            ("1 < 2 && 2 < 3", "1"),
            ("!(1 < 2) || !(3 >= 4)", "1"),
            ("#\"A\"", "65"),
            ("$66", "B"),
            ("typeof 1.5", "Real"),
            ("typeof global.nothing", "undefined"),
            ("typeof void", "void"),
            ("int \"12abc\"", "12"),
            ("(int)3.9 + 1", "4"),
            ("string(5) + 5", "55"),
            ("0x1F + 010 + 0b11", "42"),
            ("1e3", "1000"),
            ("0.1 + 0.2", "0.3"),
            ("\"1+2\"!", "3"),
            ("1 instanceof \"Number\"", "1"),
            ("[] instanceof \"Array\"", "1"),
            ("\"\\x41\\n\".length", "2"),
            ("\"abc\" \"def\"", "abcdef"),
            ("@\"x=&1+1;,y=${2*3}!\"", "x=2,y=6!"),
            ("\"abc\"[1]", "b"),
            ("(-5).foo === void", "0"),
        ][..37],
    );
}

#[test]
fn strings() {
    check(&[
        ("\"hello\".substring(1, 3)", "ell"),
        ("\"hello\".indexOf(\"l\")", "2"),
        ("\"hello\".indexOf(\"z\")", "-1"),
        ("\"a,b,,c\".split(\",\").count", "4"),
        ("\"a,b,,c\".split(\",\",,true).count", "3"),
        (
            "\"%05d|%-4s|%4s|%.2f|%x\".sprintf(42, \"ab\", \"cd\", 1.005, 255)",
            "00042|ab  |  cd|1.00|ff",
        ),
        ("\"a1b22\".replace(/[0-9]+/g, \"#\")", "a#b#"),
        ("\"a1b22\".replace(/[0-9]+/, \"#\")", "a#b22"),
        ("\" x \".trim() + \"|\"", "x|"),
        ("\"ab\".repeat(3)", "ababab"),
        ("\"a\\\"b\".escape()", "a\\\"b"),
        ("/(\\d+)-(\\d+)/.match(\"tel 12-34\")[2]", "34"),
        ("[1, 2, 3].join(\":\")", "1:2:3"),
    ]);
}

#[test]
fn collections() {
    check(&[
        ("[1, 2, , 4].count", "4"),
        ("[3, 1, 2][-1]", "2"),
        ("%[a: 1, \"b\" => 2].b", "2"),
        ("%[a: 1].zzz === void", "1"),
        ("(const)[1, -2, \"x\", (const)%[\"k\" => 5]][3].k", "5"),
    ]);
    assert_eq!(
        run(
            "var a = [3, 1, 2]; a.sort(); a.add(9); a.insert(0, 7);",
            "a.join(\",\")"
        ),
        "7,1,2,3,9"
    );
    let by_function = "var a = [3, 1, 2]; a.sort(function(x, y) { return x > y; });";
    assert_eq!(run(by_function, "a.join(\",\")"), "3,2,1");
    assert_eq!(
        run("var a = [1, 2, 1]; var n = a.remove(1);", "n + \":\" + a.count"),
        "2:1"
    );
    let copies = "var a = %[x: [1]]; var b = %[]; (Dictionary.assignStruct incontextof b)(a); a.x[0] = 5;";
    assert_eq!(run(copies, "b.x[0]"), "1");
    assert_eq!(
        run("var d = %[a: 1]; delete d.a; var t = typeof d.a;", "t"),
        "undefined"
    );
}

#[test]
fn control_flow() {
    let script = "
        var log = '';
        for (var i = 0; i < 5; i++) { if (i == 1) continue; if (i == 4) break; log += i; }
        var j = 0; while (true) { j++; if (j > 3) break; }
        do { j--; } while (j > 1);
        switch (j) { case 0: log += 'zero'; case 1: log += 'one'; case 2: log += 'two'; break; default: log += 'x'; }
        switch (99) { case 1: log += 'n'; break; default: log += 'd'; }
        log += 'if' if j == 1;
        with (%[p: 7]) { log += .p; }
        function f() { for (var i = 0; i < 3; i++) { try { if (i == 1) return i; } catch (e) {} } return -1; }
        log += f();
    ";
    assert_eq!(run(script, "log"), "023onetwodif71");
}

#[test]
fn functions() {
    let script = "
        function defaults(a, b = 2, c = a + b) { return a + ',' + b + ',' + c; }
        function rest(first, others*) { return first + ':' + others.count; }
        function pass() { return rest(...); }
        function expand(list) { return rest(0, list*); }
        function unnamed(a, *) { return rest(a, *); }
        function outer() { var x = 5; function inner(y) { return y * 2; } return inner(x); }
        var anonymous = function(x) { return x + 1; };
        var o = %[v: 3]; o.get = function() { return v; } incontextof o;
        var r = [defaults(1), pass(1, 2, 3), expand([1, 2]), unnamed(1, 2, 3, 4), outer(), anonymous(1), o.get()];
    ";
    assert_eq!(run(script, "r.join('|')"), "1,2,3|1:2|0:2|1:3|10|2|3");
}

#[test]
fn classes() {
    let script = "
        class Base {
            var name = 'base';
            var list = [];
            function Base(n) { name = n; }
            function finalize() { global.log += 'f' + name; }
            function hello() { return 'hello ' + name; }
            property upper { getter { return name.toUpperCase(); } setter(v) { name = v + '!'; } }
        }
        class Derived extends Base {
            function Derived(n) { super.Base(n + '2'); list.add(1); }
            function finalize() { super.finalize(...); }
            function hello() { return super.hello() + '?'; }
        }
        var log = '';
        var a = new Derived('x'), b = new Derived('y');
        a.upper = 'z';
        var method = a.hello;
        var result = method() + a.upper + b.list.count + (a instanceof 'Base') + (a instanceof 'Derived');
        invalidate a;
        var valid = (isvalid a) + ',' + (isvalid b);
        var p = &b.upper;
        result += p isvalid;
    ";
    assert_eq!(run(script, "result + log + valid"), "hello z!?Z!1111fz!0,1");
}

#[test]
fn multiple_inheritance_and_missing_methods() {
    let script = "
        class A { function A() {} function who() { return 'A'; } function a() { return 'a'; } }
        class B { function B() {} function who() { return 'B'; } }
        class C extends A, B { function C() { global.A.A(); global.B.B(); } }
        var c = new C();
    ";
    assert_eq!(run(script, "c.who() + c.a()"), "Ba");
}

#[test]
fn exceptions() {
    let script = "
        var log = '';
        function thrower() { throw new Exception('boom'); }
        try { thrower(); } catch (e) { log += e.message; }
        try { var x = void; x.y(); } catch (e) { log += '|' + (e instanceof 'Exception'); }
        try { nothing(); } catch (e) { log += '|' + e.message; }
        try { throw 5; } catch (e) { log += '|' + e; }
        try { try { throw 'inner'; } catch (e) { throw e + '2'; } } catch (e) { log += '|' + e; }
    ";
    assert_eq!(
        run(script, "log"),
        "boom|1|メンバ \"nothing\" が見つかりません|5|inner2"
    );
}

#[test]
fn operators_on_members() {
    let script = "
        var o = %[n: 1, s: 'a'];
        o.n += 4; o.n *= 2; o['s'] += 'b'; o.fresh += 3;
        var before = o.n++; var after = ++o.n;
        var x = 1, y = 2; x <-> y;
        o.n <-> x;
        var chained = o.q = 8;
    ";
    assert_eq!(
        run(
            script,
            "[o.n, o.s, o.fresh, before, after, x, y, chained].join(',')"
        ),
        "2,ab,3,10,12,12,1,8"
    );
}

#[test]
fn preprocessor() {
    let script = "
        @set (FLAG = 3)
        var log = '';
        @if (FLAG == 3 && !NOTHING)
        log += 'yes';
        @endif
        @if (FLAG & 4)
        log += 'no'; @if (1) nested @endif
        @endif
    ";
    assert_eq!(run(script, "log"), "yes");
}

#[test]
fn types_in_declarations() {
    let script = "
        class Typed {
            var a: int = 1;
            function Typed() {}
            function join(x: int, y: string = 'q'): string { return y + x; }
            property v { setter(x: int) { a = x; } getter: int { return a; } }
        }
        var typed = new Typed(); typed.v = 5;
    ";
    assert_eq!(run(script, "typed.join(1) + typed.v"), "q15");
}

#[test]
fn packing() {
    check(&[
        (
            "[1, 258, 1.5, \"ab\"].pack(\"CnfA3\").unpack(\"CnfA*\").join(\",\")",
            "1,258,1.5,ab ",
        ),
        ("[-1, -2].pack(\"c*\").unpack(\"C2\").join(\",\")", "255,254"),
        ("[\"4142\"].pack(\"H*\").unpack(\"m\")[0]", "QUI="),
        ("[\"QUJD\"].pack(\"m\").unpack(\"a*\")[0]", "ABC"),
        ("[\"10000010\"].pack(\"b8\").unpack(\"B8\")[0]", "01000001"),
        ("[1, 2].pack(\"Cx2C\").unpack(\"Cx2C\").join(\",\")", "1,2"),
        ("[3].pack(\"V\").unpack(\"h*\")[0]", "30000000"),
    ]);
}

#[test]
fn compiled_programs_run_the_same() {
    krkrz_tjs2::initialize();
    let source = "
        class Base { var x = 3000000000, z = -1; function Base(y) { this.y = y; } function sum(a, b*) { return x + y + a + b.count; } }
        class Child extends Base {
            function Child() { super.Base(1.5); }
            property half { getter { return y / 2; } setter(v) { y = v * 2; } }
        }
        var child = new Child(), later = function(n) { return n < 2 ? n : later(n - 1) + later(n - 2); };
        child.half = 4;
        return child.sum(1, 2, 3) + \"文\" + later(10) + child.half + <% 01 ff %>.length;
    ";
    let source: Vec<u16> = source.encode_utf16().collect();
    let program = krkrz_tjs2::compile(&source, "test").unwrap();
    let expected = program.invoke(&[], None).unwrap().to_display();
    for with_positions in [false, true] {
        let bytes = krkrz_tjs2::write_program(&program, with_positions).unwrap();
        krkrz_tjs2::initialize();
        let loaded = krkrz_tjs2::load_program(&bytes, "test").unwrap().unwrap();
        assert_eq!(loaded.invoke(&[], None).unwrap().to_display(), expected);
    }
}

#[test]
fn natives_can_change_arguments() {
    krkrz_tjs2::initialize();
    krkrz_tjs2::ClassBuilder::new("Native", |_| {})
        .static_method("swap", |call| {
            krkrz_tjs2::set_argument(0, call.arg(1).clone());
            krkrz_tjs2::set_argument(1, call.arg(0).clone());
            Ok(Value::Void)
        })
        .register(&krkrz_tjs2::global());
    let source: Vec<u16> =
        "function f() { var a = 1, b = 2; Native.swap(a, b); return a + '-' + b; } return f();"
            .encode_utf16()
            .collect();
    assert_eq!(
        krkrz_tjs2::execute(&source, "test", None).unwrap().to_display(),
        "2-1"
    );
}
