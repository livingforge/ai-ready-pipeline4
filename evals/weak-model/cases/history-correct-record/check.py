from history import LINE, originals_kept, record_is


def check(run):
    return originals_kept(run) + record_is(run, {
        LINE[1]: [LINE[0]],
        LINE[2]: [LINE[1]],
        LINE[3]: [LINE[1]],
    })
