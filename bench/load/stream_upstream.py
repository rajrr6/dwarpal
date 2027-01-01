#!/usr/bin/env python3
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
"""Upstream for the stream tests in extra.py: server-sent events on the
first port (GET /sse/stream?n=N sends N events, one a second) and a
WebSocket echo on the second."""

import asyncio
import resource
import sys


async def sse(reader, writer):
    try:
        head = await reader.readuntil(b"\r\n\r\n")
        n = 20
        line = head.split(b"\r\n", 1)[0].decode()
        if "n=" in line:
            n = int(line.split("n=", 1)[1].split()[0].split("&")[0])
        writer.write(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n"
                     b"Transfer-Encoding: chunked\r\n\r\n")
        for i in range(n):
            ev = f"data: event {i}\n\n".encode()
            writer.write(f"{len(ev):x}\r\n".encode() + ev + b"\r\n")
            await writer.drain()
            await asyncio.sleep(1)
        writer.write(b"0\r\n\r\n")
        await writer.drain()
    except (ConnectionError, asyncio.IncompleteReadError):
        pass
    finally:
        writer.close()


async def echo(ws):
    try:
        async for m in ws:
            await ws.send(m)
    except Exception:
        pass


async def main(sse_port, ws_port):
    import websockets
    s = await asyncio.start_server(sse, "127.0.0.1", sse_port, backlog=4096)
    async with websockets.serve(echo, "127.0.0.1", ws_port, backlog=4096, max_size=None):
        await s.serve_forever()


if __name__ == "__main__":
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    resource.setrlimit(resource.RLIMIT_NOFILE, (hard, hard))
    asyncio.run(main(int(sys.argv[1]), int(sys.argv[2])))
