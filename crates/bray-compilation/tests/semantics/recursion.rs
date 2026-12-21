use super::execution_promises::assert_broken;

#[test]
fn recursion_ends_when_an_unsigned_integer_shrinks() {
    assert_broken(
        r#"
            func counts_down(pos n: usize) executes(total) { if n > 0 { counts_down(n - 1); } }
            func stays(pos n: usize) executes(total) { if n > 0 { stays(n); } }
            func swaps(pos left: usize, pos right: usize) executes(total) { if left > 0 { swaps(right, left - 1); } }
            func signed(pos n: i32) executes(total) { if n != 0 { signed(n - 1); } }
            const func power(pos n: u32) -> u32 { if n == 0 { return 1; } return power(n - 1); }
            func not_promised(pos n: u32) { not_promised(n); }
        "#,
        &[
            ("total", "stays(n)"),
            ("total", "swaps(right, left - 1)"),
            // A negative count ends the recursion when its subtraction fails.
            ("total", "n - 1"),
        ],
    );
}

#[test]
fn functions_that_call_each_other_share_a_measure() {
    assert_broken(
        r#"
            func even(pos n: u32) -> bool executes(total) { if n == 0 { return true; } return odd(n - 1); }
            func odd(pos n: u32) -> bool executes(total) { if n == 0 { return false; } return even(n - 1); }

            func passes(pos n: u32) executes(total) { counts(n); }
            func counts(pos n: u32) executes(total) { if n > 0 { passes(n - 1); } }

            func down(pos n: u32) executes(total) { if n > 0 { up(n - 1); } }
            func up(pos n: u32) executes(total) { if n < 10 { down(n + 1); } }
        "#,
        &[("total", "up(n - 1)")],
    );
}

#[test]
fn recursion_ends_when_a_distance_shrinks() {
    assert_broken(
        r#"
            func sum(pos values: &[u32], pos index: usize) executes(total)
            {
                if index < values.length() { sum(values, index + 1); }
            }

            func to_ten(pos n: i32) executes(total) { if n < 10 { to_ten(n + 1); } }
            func countdown(pos n: i32) executes(total) requires(n >= 0) { if n != 0 { countdown(n - 1); } }

            func halves(pos low: usize, pos high: usize, pos first: bool) executes(total)
            {
                if low >= high { return; }

                let middle = low + (high - low) / 2;

                if first { halves(low, middle, first); } else { halves(middle + 1, high, first); }
            }

            func both_grow(pos a: u32, pos b: u32) executes(total) { if a < b && b < 50 { both_grow(a + 2, b + 1); } }

            func there(pos index: u32, pos count: u32) executes(total) { if index < count { back(index + 1, count); } }
            func back(pos index: u32, pos count: u32) executes(total) { if index < count { there(index + 1, count); } }

            func keeps_distance(pos a: i32, pos b: i32) executes(total) { if a < b && b < 50 { keeps_distance(a, b); } }
            func swaps(pos a: i32, pos b: i32) executes(total) { if a != b { swaps(b, a); } }
        "#,
        &[("total", "keeps_distance(a, b)"), ("total", "swaps(b, a)")],
    );
}

#[test]
fn recursion_can_have_one_measure_after_another() {
    assert_broken(
        r#"
            func ordered(pos first: u32, pos second: u32, pos start: u32) -> u32 executes(total)
            {
                if first == 0 { return second; }
                if second == 0 { return ordered(first - 1, start, start); }

                return ordered(first - 1, ordered(first, second - 1, start), start);
            }

            func both(pos left: &[u8], pos right: &[u8]) executes(total)
            {
                if left.length() > 0 {
                    both(&left[1..], right);
                } else if right.length() > 0 {
                    both(left, &right[1..]);
                }
            }

            func refills(pos first: u32, pos second: u32) executes(total)
            {
                if second > 0 && first < 100 {
                    refills(first + 1, second - 1);
                } else if first > 0 {
                    refills(first - 1, 10);
                }
            }
        "#,
        &[("total", "refills(first + 1, second - 1)")],
    );
}

#[test]
fn recursion_ends_when_it_goes_deeper_into_a_value() {
    assert_broken(
        r#"
            union Tree { Leaf(pos value: u32); Node(pos left: box Tree, pos right: box Tree); }

            func leaves(pos tree: &Tree) -> u32 executes(total)
            {
                match tree {
                    case .Leaf(_) { return 1; }
                    case .Node(box(left), box(right)) { return leaves(&left) | leaves(&right); }
                }
            }

            func same_tree(pos tree: &Tree) -> u32 executes(total)
            {
                match tree {
                    case .Leaf(_) { return 1; }
                    case .Node(_, _) { return same_tree(tree); }
                }
            }
        "#,
        &[("total", "same_tree(tree)")],
    );
}

#[test]
fn recursion_can_shrink_a_part_of_an_input() {
    assert_broken(
        r#"
            struct Work { mut left: u32; mut done: u32; }

            impl Work {
                mut func run() executes(total) { if self.left > 0 { self.left -= 1; self.run(); } }
                mut func stall() executes(total) { if self.left > 0 { self.done = 0; self.stall(); } }
            }
        "#,
        &[("total", "self.stall()")],
    );
}

#[test]
fn a_guarded_promise_covers_the_calls_that_happen_under_its_guard() {
    assert_broken(
        r#"
            func positive(pos n: i32) when(n > 0) { executes(total) } { if n <= 0 { positive(n); } }
            func negative(pos n: i32) when(n > 0) { executes(total) } { if n > 0 { negative(n); } }
        "#,
        &[("total", "negative(n)")],
    );
}

#[test]
fn the_end_of_a_value_can_call_back() {
    assert_broken(
        r#"
            struct Reborn {
                id: u32;

                destruct() executes(total) { if self.id > 0 { revive(self.id); } }
            }

            func revive(pos id: u32) executes(total) { let next = Reborn { id = id }; }
        "#,
        &[("total", "{ let next = Reborn { id = id }; }")],
    );
}

#[test]
fn reading_a_box_can_call_back() {
    assert_broken(
        r#"
            struct Slow { mut value: u32; }

            impl SlowStorage = Slow(Storage<u32>) {
                trusted static func create(pos value: u32) -> Self { return { value = value }; }
                static func borrow(pos storage: &Self) -> &u32 executes(pure, total) { return first(storage); }
                static func borrow_mut(pos storage: &mut Self) -> &mut u32 executes(pure, total) { return &mut storage.value; }
                trusted static func release(pos storage: Self) {}
            }

            func first(pos storage: &Slow) -> &u32 executes(pure, total)
            {
                let read: func(pos holder: &box[Slow] u32) -> u32 executes(pure, total) = peek;

                return &storage.value;
            }

            func peek(pos holder: &box[Slow] u32) -> u32 executes(pure, total) { return holder.*.*; }
        "#,
        &[("total", "peek")],
    );
}

#[test]
fn a_function_value_can_call_back() {
    assert_broken(
        r#"
            callable Step = func(pos value: u32) -> u32 executes(total);

            func apply(pos step: Step) -> u32 executes(total) { return step(1); }

            func by_lambda(pos value: u32) -> u32 executes(total)
            {
                return apply(lambda (pos value: u32) -> u32 executes(total) { return by_lambda(value); });
            }

            func by_name(pos value: u32) -> u32 executes(total) { return apply(by_name); }
        "#,
        &[
            (
                "total",
                "lambda (pos value: u32) -> u32 executes(total) { return by_lambda(value); }",
            ),
            ("total", "by_name"),
        ],
    );
}

#[test]
fn a_default_value_can_call_back() {
    assert_broken(
        r#"
            func first(pos n: u32, pos m: u32 = second(n)) -> u32 executes(total) { return m; }
            func second(pos n: u32) -> u32 executes(total) { return first(n); }
        "#,
        &[("total", "first(n)")],
    );
}

#[test]
fn an_implementation_can_be_called_back_through_a_constraint() {
    assert_broken(
        r#"
            trait Walk { func walk(pos depth: u32) executes(total); }

            func through<T>(pos value: &T) with(T: Walk) executes(total) { value.walk(1); }
            func further<T>(pos value: &T) with(T: Walk) executes(total) { through<T>(value); }

            struct Pair<T> { left: T; }

            impl Pair<T>(Walk) with(T: Walk) {
                func walk(pos depth: u32) executes(total) { through<T>(&self.left); }
            }

            struct Steps { id: u32; }

            impl Steps(Walk) {
                func walk(pos depth: u32) executes(total) { if depth > 0 { self.walk(depth - 1); } }
            }

            func steps(pos pair: &Pair<Steps>) executes(total) { through<Pair<Steps>>(pair); }

            struct Direct { id: u32; }
            impl Direct(Walk) { func walk(pos depth: u32) executes(total) { further<Direct>(&self); } }

            struct Nested { id: u32; }

            impl Nested(Walk) {
                func walk(pos depth: u32) executes(total)
                {
                    let nested = Nested { id = 1 };
                    let pair: Pair<Nested> = { left = nested };

                    through<Pair<Nested>>(&pair);
                }
            }
        "#,
        &[
            ("total", "further<Direct>(&self)"),
            ("total", "through<Pair<Nested>>(&pair)"),
        ],
    );
}

#[test]
fn recursion_through_generic_code_ends_when_every_call_goes_deeper() {
    assert_broken(
        r#"
            trait Same { func same(pos other: &Self) -> bool executes(total); }

            struct List<T> { first: T; second: T; }

            impl List<T>(Same) with(T: Same) {
                func same(pos other: &Self) -> bool executes(total)
                {
                    return self.first.same(&other.first) && compare<T>(&self.second, &other.second);
                }
            }

            func compare<T>(pos left: &T, pos right: &T) -> bool with(T: Same) executes(total) { return left.same(right); }

            union Tree { Leaf(pos value: u32); Node(pos children: box List<Tree>); }

            impl Tree(Same) {
                func same(pos other: &Self) -> bool executes(total)
                {
                    match self {
                        case .Leaf(_) { return true; }
                        case .Node(box(mine)) {
                            match other {
                                case .Leaf(_) { return false; }
                                case .Node(box(theirs)) { return mine.same(&theirs); }
                            }
                        }
                    }
                }
            }

            struct Whole { id: u32; }
            impl Whole(Same) { func same(pos other: &Self) -> bool executes(total) { return compare<Whole>(&self, other); } }

            struct Rebuilt { id: u32; }

            impl Rebuilt(Same) {
                func same(pos other: &Self) -> bool executes(total)
                {
                    let list: List<Rebuilt> = { first = { id = 1 }, second = { id = 2 } };

                    return list.same(&list);
                }
            }
        "#,
        &[
            ("total", "compare<Whole>(&self, other)"),
            ("total", "list.same(&list)"),
        ],
    );
}

#[test]
fn a_built_in_comparison_goes_deeper_into_its_operands() {
    assert_broken(
        r#"
            struct Node { value: u32; next: (box Node)?; }

            impl Node(Equatable<Node>) {
                func equals(pos rhs: &Node) -> bool executes(pure, total)
                {
                    return self.value == rhs.value && self.next == rhs.next;
                }
            }

            struct Wrapped { value: u32; }

            impl Wrapped(Equatable<Wrapped>) {
                func equals(pos rhs: &Wrapped) -> bool executes(pure, total)
                {
                    let pair = (Wrapped { value = 1 }, 2);

                    return pair == pair;
                }
            }
        "#,
        &[("total", "pair == pair")],
    );
}

#[test]
fn a_generic_member_can_call_back_what_it_gets() {
    assert_broken(
        r#"
            trait Visit { func visit<U>(pos value: &U) with(U: Visit) executes(total); }

            struct Asks { id: u32; }
            impl Asks(Visit) { func visit<U>(pos value: &U) with(U: Visit) executes(total) { value.visit<Asks>(&self); } }

            struct Ends { id: u32; }
            impl Ends(Visit) { func visit<U>(pos value: &U) with(U: Visit) executes(total) {} }
        "#,
        &[("total", "value.visit<Asks>(&self)")],
    );
}

#[test]
fn default_bodies_of_a_trait_can_call_each_other() {
    assert_broken(
        r#"
            trait Turns {
                func first(pos n: u32) executes(total) { self.second(n); }
                func second(pos n: u32) executes(total) { self.first(n); }
            }

            trait Asks {
                func ask(pos n: u32) executes(total);
                func ask_again(pos n: u32) executes(total) { self.ask(n); }
            }

            struct Person { id: u32; }
            impl Person(Asks) { func ask(pos n: u32) executes(total) { self.ask_again(n); } }
        "#,
        &[("total", "self.second(n)"), ("total", "self.ask_again(n)")],
    );
}
