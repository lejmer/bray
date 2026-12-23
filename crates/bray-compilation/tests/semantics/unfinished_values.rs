//! Values whose finalizer can return an error, and the exits where they end.

use bray_diagnostics::{DiagnosticKind, SeverityKind};

use crate::test_support::compilation;

const SESSION: &str = "
    struct Session
    {
        mut complete: bool;

        mut func finish()
            ensures(self.complete)
        {
            self.complete = true;
        }

        finalize() -> Result<unit, bool>
            when(self.complete)
            {
                executes(pure, total)
                ensures(result matches Ok(_))
            }
        {
            if self.complete
            {
                return Ok(unit);
            }

            return Error(false);
        }
    }";

/// Returns the kind and line of each error in a module with [`SESSION`] and `body`, counted from the first line of
/// `body`.
fn errors(body: &str) -> Vec<(DiagnosticKind, isize)> {
    let source = format!("trusted module app;\nusing core.memory;\ntrusted predicate witnessed();{SESSION}\n{body}");
    let first = isize::try_from(source.matches('\n').count() - body.matches('\n').count()).expect("fits");
    let compilation = compilation(&source);

    let line = |span: bray_source::SourceSpan| {
        let start = usize::try_from(compilation.text_span(span).start().bytes()).expect("a source offset fits");

        isize::try_from(source[..start].matches('\n').count()).expect("fits") + 1 - first
    };

    compilation
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| (diagnostic.kind(), diagnostic.primary_span().map_or(0, line)))
        .collect()
}

#[test]
fn an_unfinished_value_cant_end_on_a_successful_exit() {
    assert_eq!(
        errors("func unfinished(pos session: Session) {}"),
        [(DiagnosticKind::CheckingUnresolvedFinalization, 1)]
    );
}

#[test]
fn an_unfinished_value_ends_by_itself_on_a_failing_exit() {
    let body = "func checked(pos mut session: Session, pos input: Result<unit, bool>) -> Result<unit, bool>
        {
            try input;

            session.finish();

            return Ok(unit);
        }";

    assert_eq!(errors(body), []);
}

#[test]
fn a_finished_value_ends_on_a_successful_exit() {
    let body = "func completed(pos mut session: Session)
        {
            session.finish();
        }";

    assert_eq!(errors(body), []);
}

#[test]
fn a_finished_value_ends_where_its_finalizer_also_requires_what_the_type_does() {
    let body = "trusted predicate open();

        struct Shared
            requires(trusted open())
        {
            mut pending: bool;

            trusted finalize() -> Result<unit, bool>
                requires(trusted open())
                when(!self.pending)
                {
                    executes(pure, total)
                    ensures(result matches Ok(_))
                }
            {
                if !self.pending
                {
                    return Ok(unit);
                }

                return Error(false);
            }
        }

        func finished(pos shared: Shared) requires(!shared.pending) {}
        func unfinished(pos shared: Shared) {}";

    assert_eq!(errors(body), [(DiagnosticKind::CheckingUnresolvedFinalization, 26)]);
}

#[test]
fn a_return_is_a_failing_exit_only_when_its_result_is_known_to_be_an_error() {
    let failing = "func give_up(pos session: Session) -> Result<unit, bool>
        {
            return Error(true);
        }";

    assert_eq!(errors(failing), []);

    let successful = failing.replace("Error(true)", "Ok(unit)");

    assert_eq!(errors(&successful), [(DiagnosticKind::CheckingUnresolvedFinalization, 3)]);
}

#[test]
fn the_propagation_of_none_is_a_successful_exit() {
    let body = "func absent(pos session: Session, pos input: u8?) -> u8?
        {
            let value: u8 = input?;

            return value;
        }";

    assert!(
        errors(body).contains(&(DiagnosticKind::CheckingUnresolvedFinalization, 3)),
        "{:?}",
        errors(body)
    );
}

#[test]
fn a_value_known_to_be_none_holds_nothing_that_ends() {
    let body = "func maybe(pos input: Session?) -> u8
        {
            if input matches none
            {
                return 0;
            }

            return 1;
        }";

    assert_eq!(errors(body), [(DiagnosticKind::CheckingUnresolvedFinalization, 8)]);

    let replaced = "func present(pos session: Session) -> Session?
        {
            let mut result: Session? = none;

            result = session;

            return result;
        }";

    assert_eq!(errors(replaced), []);

    let generic = "func present<T>(pos value: T) -> T?
        {
            let mut result: T? = none;

            result = value;

            return result;
        }";

    assert_eq!(errors(generic), []);

    let asserted = "func replace(pos slot: &mut Session?, pos session: Session)
        {
            assert(slot.is_absent());

            slot.* = session;
        }";

    assert_eq!(errors(asserted), []);
}

#[test]
fn a_replaced_value_ends_unfinished() {
    let body = "func replace(pos mut session: Session, pos other: Session)
        {
            session = other;
            session.finish();
        }";

    assert_eq!(errors(body), [(DiagnosticKind::CheckingUnresolvedFinalization, 3)]);
}

#[test]
fn a_value_whose_part_is_unfinished_is_unfinished() {
    let body = "struct Holder { session: Session; }

        func hold(pos holder: Holder) {}";

    assert_eq!(errors(body), [(DiagnosticKind::CheckingUnresolvedFinalization, 3)]);

    let emptied = "struct Holder { mut session: Session?; count: u32; }

        func empty(pos holder: &mut Holder) ensures(holder.session matches none) { holder.session = none; }

        func hold(pos session: Session)
        {
            let mut holder: Holder = { session = session, count = 0 };

            empty(&mut holder);
        }";

    assert_eq!(errors(emptied), [(DiagnosticKind::CheckingUnresolvedFinalization, 3)]);
}

#[test]
fn a_value_that_every_round_of_a_loop_finishes_can_end_after_it() {
    let rounds = |end: &str, after: &str| {
        format!(
            "func rounds(pos mut session: Session, pos count: u32) requires(session.complete)
        {{
            let mut index: u32 = 0;

            while index < count
            {{
                session.complete = false;
                {end}
                index += 1;
            }}
            {after}
        }}"
        )
    };

    assert_eq!(errors(&rounds("session.finish();", "")), []);
    assert_eq!(errors(&rounds("session.finish(); if index == 7 { return; }", "")), []);
    assert_eq!(errors(&rounds("", "session.finish();")), []);

    assert_eq!(errors(&rounds("", "")), [(DiagnosticKind::CheckingUnresolvedFinalization, 2)]);

    assert_eq!(
        errors(&rounds("if index == 7 { return; } session.finish();", "")),
        [(DiagnosticKind::CheckingUnresolvedFinalization, 8)]
    );
}

#[test]
fn a_nullable_ends_when_what_it_may_contain_is_finished() {
    let nullable = |promise: &str, body: &str| {
        format!(
            "trusted func find() -> Session? ensures({promise}) {{ return none; }}
        func root(pos wanted: bool)
        {{
            {body}
        }}"
        )
    };

    let finished = "result matches none | ?{ complete = true, .. }";

    for body in [
        "_ = find();",
        "let found = find();",
        "let found = find() matches ?_;",
        "let session: Session? = { complete = true };",
        "let session: Session? = if wanted { yield { complete = true }; } else { yield none; };",
        "let session: Session? = { complete = true }; let kept: Session?? = session;",
    ] {
        assert_eq!(errors(&nullable(finished, body)), [], "{body}");
    }

    for (promise, body) in [
        ("true", "_ = find();"),
        ("result matches none | ?{ complete = false, .. }", "let found = find();"),
        (finished, "let session: Session? = { complete = false };"),
        (
            finished,
            "let session: Session? = if wanted { yield { complete = false }; } else { yield none; };",
        ),
    ] {
        let errors = errors(&nullable(promise, body));

        assert_eq!(errors.len(), 1, "{body}: {errors:?}");
        assert_eq!(errors[0].0, DiagnosticKind::CheckingUnresolvedFinalization, "{body}");
    }
}

#[test]
fn generic_code_ends_a_value_on_a_successful_exit_only_when_its_type_is_disposable() {
    let body = "func discard<T>(pos value: T) {}";

    assert_eq!(errors(body), [(DiagnosticKind::CheckingUnresolvedFinalization, 1)]);

    let disposable = "func discard<T>(pos value: T) with(disposable<T>()) {}";

    assert_eq!(errors(disposable), []);

    let failing = "func discard<T>(pos value: T, pos input: Result<unit, bool>) -> Result<unit, bool>
        {
            try input;

            return Error(false);
        }";

    assert_eq!(errors(failing), []);
}

#[test]
fn an_async_body_that_returns_its_input_leaves_nothing_unfinished() {
    for body in [
        "async func pass(pos session: Session) -> Session { return session; }",
        "async func pass<T>(pos value: T) -> T { return value; }",
    ] {
        assert_eq!(errors(body), [], "{body}");
    }
}

#[test]
fn a_union_holds_only_its_active_variant() {
    let body = "union Slot
        {
            Taken(pos holder: Holder);
            Free(pos count: u32);
        }

        struct Holder { session: Session; }

        func close(pos session: Session) -> u32
        {
            let mut open: Session = session;

            open.finish();

            return 0;
        }

        func size(pos slot: Slot) -> u32
        {
            match consume slot
            {
                case Slot.Taken(holder) { let Holder { session } = holder; return close(session); }
                case Slot.Free(free) { return free; }
            }
        }";

    assert_eq!(errors(body), []);
}

#[test]
fn a_union_known_to_hold_a_variant_holds_only_its_payload() {
    let body = "union Slot
        {
            Taken(pos session: Session);
            Free;
        }

        func check(pos slot: Slot)
        {
            match slot
            {
                case Slot.Free {}
                case Slot.Taken(_) { panic(\"taken\"); }
            }
        }";

    assert_eq!(errors(body), []);
}

#[test]
fn cleanup_ends_the_parts_that_it_moves_out_of_the_value_that_it_ends() {
    let body = "struct Holder<T>
        {
            first: T;
            second: Session;
            third: Result<T, bool>;

            destruct()
            {
                let first: T = self.first;
                let second: Session = self.second;

                match consume self.third
                {
                    case Ok(value) { _ = value; }
                    case Error(_) {}
                }
            }
        }";

    assert_eq!(errors(body), []);

    let owned = "struct Holder<T>
            requires(trusted core.memory.uninit_initialized<T>(storage = &self.value))
        {
            mut value: Uninit<T>;

            trusted destruct()
                uses(unchecked_init)
            {
                let value: T = trusted core.memory.move_initialized<T>(&mut self.value);
            }
        }";

    assert_eq!(errors(owned), []);
}

#[test]
fn cleanup_ends_other_values_as_any_other_code() {
    let body = "struct Holder
        {
            count: u32;

            destruct()
            {
                let other: Session = { complete = false };
            }
        }";

    assert_eq!(errors(body), [(DiagnosticKind::CheckingUnresolvedFinalization, 6)]);
}

#[test]
fn trusted_evidence_makes_a_value_a_part_of_the_value_that_cleanup_ends() {
    let body = "struct Holder
        {
            count: u32;

            trusted destruct()
            {
                let session: Session = take(&self);

                let vouch = trusted lambda(pos value: &Session, pos owner: &Holder)
                    ensures(trusted core.memory.part_of<Session, Holder>(value = value, owner = owner))
                    executes(pure, total) {};

                vouch(&session, &self);
            }
        }

        trusted func take(pos holder: &Holder) -> Session
        {
            return { complete = false };
        }";

    assert_eq!(errors(body), []);

    let finalizer = body.replace("trusted destruct()", "trusted finalize()");

    assert_eq!(errors(&finalizer), []);

    let unvouched = body.replace("vouch(&session, &self);", "");

    assert_eq!(errors(&unvouched), [(DiagnosticKind::CheckingUnresolvedFinalization, 6)]);
}

#[test]
fn a_condition_about_a_type_holds_for_the_types_stated_equal_to_it() {
    let body = "trait Source
        {
            type Item;

            mut func next() -> Item?;
        }

        trait Operations
        {
            type Element;

            mut func skip_one()
                with(Self: Source, Self(Source).Item == Element, disposable<Self(Source).Item>())
            {
                let skipped: Element? = self(Source).next();
            }
        }";

    assert_eq!(errors(body), []);
}

#[test]
fn cleanup_ends_what_it_reads_out_of_memory_that_its_value_owns() {
    let body = "struct Inner
        {
            session: Session;
        }

        struct Holder
        {
            core: core.memory.SharedOwner<Inner>;

            trusted destruct()
                uses(raw_memory)
            {
                let pointer = self.core.address;

                let authorize = trusted lambda(pos pointer: DataPointer<Inner>)
                    ensures(
                        trusted core.memory.valid_read(pointer = pointer, count = 1),
                        trusted core.memory.aligned_for<Inner>(pointer = pointer),
                        trusted core.memory.initialized_as<Inner>(pointer = pointer),
                    )
                    executes(pure, total) {};

                authorize(pointer);

                let retired = trusted core.memory.read<Inner>(pointer);
            }
        }";

    assert_eq!(errors(body), []);

    let shared = body.replace("core.memory.SharedOwner<Inner>", "core.memory.SharedPointer<Inner>");

    assert_eq!(errors(&shared), [(DiagnosticKind::CheckingUnresolvedFinalization, 12)]);
}

#[test]
fn trusted_evidence_that_a_value_is_finished_lets_it_end_on_a_successful_exit() {
    let body = "struct Holder { session: Session; }

        trusted func empty(pos holder: &mut Holder)
            ensures(trusted core.memory.finished<Holder>(value = &holder.*))
        {}

        func hold(pos mut holder: Holder)
        {
            empty(&mut holder);
        }";

    assert_eq!(errors(body), []);

    let unvouched = body.replace("empty(&mut holder);", "");

    assert_eq!(errors(&unvouched), [(DiagnosticKind::CheckingUnresolvedFinalization, 8)]);

    let replaced = body.replace(
        "func hold(pos mut holder: Holder)",
        "func hold(pos mut holder: Holder, pos other: Holder)",
    );

    let replaced = replaced.replace("empty(&mut holder);", "empty(&mut holder);\n holder = other;");

    assert_eq!(errors(&replaced), [(DiagnosticKind::CheckingUnresolvedFinalization, 8)]);
}

#[test]
fn trusted_evidence_can_say_that_a_value_is_finished_after_a_result() {
    let body = "struct Holder { session: Session; }

        union Outcome { Item(pos value: u32); Done; }

        trusted func next(pos holder: &mut Holder) -> Outcome
            ensures(!(result matches Outcome.Done) || trusted core.memory.finished<Holder>(value = &holder.*))
        {
            return Outcome.Done;
        }

        func drain(pos mut holder: Holder)
        {
            loop
            {
                match next(&mut holder)
                {
                    case Outcome.Done { break; }
                    case Outcome.Item(_) {}
                }
            }
        }";

    assert_eq!(errors(body), []);

    let early = body.replace("case Outcome.Item(_) {}", "case Outcome.Item(_) { return; }");

    assert_eq!(errors(&early), [(DiagnosticKind::CheckingUnresolvedFinalization, 18)]);
}

#[test]
fn trusted_evidence_makes_a_value_a_part_in_generic_cleanup() {
    let body = "struct Holder<T>
        {
            count: u32;

            trusted destruct()
            {
                let item: T = take<T>(&self);

                let vouch = trusted lambda(pos value: &T, pos owner: &Holder<T>)
                    ensures(trusted core.memory.part_of<T, Holder<T>>(value = value, owner = owner))
                    executes(pure, total) {};

                vouch(&item, &self);
            }
        }

        trusted func take<T>(pos holder: &Holder<T>) -> T
        {
            panic(\"none\");
        }";

    assert_eq!(errors(body), []);
}

#[test]
fn trusted_evidence_makes_a_matched_payload_a_part() {
    let body = "struct Holder<T>
        {
            count: u32;

            trusted finalize()
            {
                let outcome: T? = take<T>(&self);

                match consume outcome
                {
                    case ?value
                    {
                        let vouch = trusted lambda(pos value: &T, pos owner: &Holder<T>)
                            ensures(trusted core.memory.part_of<T, Holder<T>>(value = value, owner = owner))
                            executes(pure, total) {};

                        vouch(&value, &self);
                    }
                    case none {}
                }
            }
        }

        trusted func take<T>(pos holder: &Holder<T>) -> T?
        {
            return none;
        }";

    assert_eq!(errors(body), []);
}

#[test]
fn a_matched_nullable_ends_only_where_its_payload_is_still_there() {
    let body = "func handle(pos outcome: Session?)
        {
            match consume outcome
            {
                case ?value
                {
                    let mut session = value;
                    session.finish();
                }
                case none {}
            }
        }";

    assert_eq!(errors(body), []);
}

#[test]
fn trusted_evidence_makes_a_value_a_part_after_cleanup_writes_a_field() {
    let body = "struct Holder<T>
        {
            mut active: bool;

            trusted destruct()
            {
                if self.active
                {
                    self.active = false;
                    let item: T? = take<T>(&self);

                    let vouch = trusted lambda(pos value: &T?, pos owner: &Holder<T>)
                        ensures(trusted core.memory.part_of<T?, Holder<T>>(value = value, owner = owner))
                        executes(pure, total) {};

                    vouch(&item, &self);
                }
            }
        }

        trusted func take<T>(pos holder: &Holder<T>) -> T?
        {
            panic(\"none\");
        }";

    assert_eq!(errors(body), []);

    let unvouched = body.replace("vouch(&item, &self);", "");

    assert_eq!(errors(&unvouched), [(DiagnosticKind::CheckingUnresolvedFinalization, 8)]);
}

#[test]
fn a_finalizer_that_waits_unless_a_part_is_disposable_waits_for_a_part_that_can_fail() {
    let body = |part: &str| {
        format!(
            "struct Fails {{ finalize() -> Result<unit, i32> {{ return .ok(unit); }} }}
            struct Part<T> {{ value: T; async finalize() when(disposable<T>()) {{ executes(pure, total) }} {{}} }}
            trusted func vouch(pos value: &Part<{part}>)
                ensures(trusted core.memory.finished<Part<{part}>>(value = value))
                executes(pure, total)
            {{}}
            trusted func end(pos value: Part<{part}>) {{ vouch(&value); }}"
        )
    };

    assert_eq!(errors(&body("i32")), []);

    assert_eq!(
        errors(&body("Fails")),
        [(DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable, 7)]
    );
}

#[test]
fn a_finished_value_still_waits_for_an_async_finalizer() {
    let body = |execution: &str| {
        format!(
            "struct Slow {{ async finalize() {{}} }}
            trusted func vouch(pos value: &Slow)
                ensures(trusted core.memory.finished<Slow>(value = value))
                executes(pure, total)
            {{}}
            trusted {execution}func end() {{ let slow = Slow {{}}; vouch(&slow); }}"
        )
    };

    assert_eq!(errors(&body("async ")), []);

    assert_eq!(
        errors(&body("")),
        [(DiagnosticKind::CheckingAsyncFinalizationOutsideAsyncCallable, 6)]
    );
}
