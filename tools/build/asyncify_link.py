#!/usr/bin/env python3
"""Adapt rustc's Emscripten link defaults to the game's abort-only Asyncify build."""

import os
import sys
from pathlib import Path


def game_link(args):
    # rustc unconditionally adds -fwasm-exceptions for em-cc even with
    # panic=abort. emcc enables Wasm EH on seeing that flag anywhere, even
    # before -fno-exceptions. Fail closed if our link contract changes.
    if "-sASYNCIFY=1" not in args or "-fno-exceptions" not in args or "-fexceptions" in args:
        raise ValueError("Expected the abort-only Asyncify game link")
    if any(arg.startswith("-sWASM_BIGINT=") or arg == "-sNO_WASM_BIGINT" for arg in args):
        raise ValueError("The web bridge requires Emscripten's default BigInt ABI")
    # Keep the SDK's default JS BigInt support. The explicit switch has been
    # deprecated. Leave every other argument, ordering and path intact.
    return [arg for arg in args if arg not in ("-fwasm-exceptions", "-sWASM_BIGINT")]


if __name__ == "__main__":
    compiler = Path(os.environ["EMSDK"]) / "upstream/emscripten/emcc"
    try:
        flags = game_link(sys.argv[1:])
    except ValueError as exc:
        sys.exit(str(exc))
    os.execv(compiler, [str(compiler), *flags])
