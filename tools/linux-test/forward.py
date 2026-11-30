"""Forward Docker's published port to the loopback-only phone daemon."""

import asyncio


async def copy(reader, writer):
    while data := await reader.read(65536):
        writer.write(data)
        await writer.drain()
    writer.write_eof()


async def forward(reader, writer):
    try:
        upstream, peer = await asyncio.open_connection("127.0.0.1", 47801)
        try:
            await asyncio.gather(copy(reader, peer), copy(upstream, writer))
        finally:
            peer.close()
    finally:
        writer.close()


async def main():
    async with await asyncio.start_server(forward, "0.0.0.0", 47800) as server:
        await server.serve_forever()


asyncio.run(main())
