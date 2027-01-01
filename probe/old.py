p='library/runtime/bootstrap/src/readiness/completion_port.bray'; s=open(p, newline='').read().replace('\r\n','\n')
a='''    _ = (queue, handle, kind, registration);

    return Ok(unit);
'''; assert a in s
s=s.replace(a,'''    _ = kind;

    return change_registration(
        queue,
        handle = handle,
        registration = registration,
        events = 7,
        operation = std.os.windows.SOCK_NOTIFY_OP_ENABLE,
        trigger = 10
    );
''')
i=s.index('            return change_registration(\n                queue,'); j=s.index('            );\n',i)+len('            );\n')
s=s[:i]+'            return Ok(unit);\n'+s[j:]
s=s.replace('    let queue = core.atomic.load<usize, 1>(&(place()).queue);\n    let lease','    let lease')
s=s.replace('''const TRIGGER: u8 = std.os.windows.SOCK_NOTIFY_TRIGGER_ONESHOT | std.os.windows.SOCK_NOTIFY_TRIGGER_LEVEL;
''','')
open(p,'w',newline='').write(s)
