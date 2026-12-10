use bgsng::ctx::Ctx;

fn run(args: &[&str]) -> (i32, String, String) {
    let (mut ctx, cap) = Ctx::for_test();
    let code = bgsng::run(args.iter().map(|s| s.to_string()).collect(), &mut ctx);
    (code, cap.stdout(), cap.stderr())
}

fn is_version_line(s: &str) -> bool {
    // bgsng 0.1.0 (<sha>, YYYY-MM-DD)\n
    let Some(rest) = s.strip_prefix("bgsng 0.1.0 (") else {
        return false;
    };
    let Some(inner) = rest.strip_suffix(")\n") else {
        return false;
    };
    let Some((sha, date)) = inner.split_once(", ") else {
        return false;
    };
    let d: Vec<&str> = date.split('-').collect();
    !sha.is_empty()
        && d.len() == 3
        && d[0].len() == 4
        && d[1].len() == 2
        && d[2].len() == 2
        && d.iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))
}

#[test]
fn version_flag_and_subcommand_print_the_same_line() {
    for args in [
        &["bgsng", "--version"][..],
        &["bgsng", "-V"],
        &["bgsng", "version"],
    ] {
        let (code, out, _) = run(args);
        assert_eq!(code, 0, "{args:?}");
        assert!(is_version_line(&out), "{args:?} printed {out:?}");
    }
}
