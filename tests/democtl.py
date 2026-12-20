"""Offline, disposable CLI for AssCode. No side effects or external processes."""
import sys

def main(args):
    if args == ["--version"]:
        print("democtl 2.0.0")
        return 0
    if args in (["--help"], ["build", "--help"]):
        print("usage: python3 -I democtl.py build --emit=json")
        return 0
    if args == ["build", "--legacy"]:
        print("verbose build output line\n" * 160, flush=True)
        print("democtl: unknown option --legacy", file=sys.stderr)
        return 2
    if args == ["build", "--emit=json"]:
        print('{"format":2,"items":[2,3,5],"sum":10}')
        return 0
    if args == ["build"]:
        print("preview only")
        return 0
    print("invalid invocation", file=sys.stderr)
    return 2

if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
