# Open-notice relay (optional)

EMAYL can tell you when a message you sent was probably opened ("Tell me when it is opened" in the writing window).
For that, a message carries a tiny picture, and something has to notice when the reader's mail program loads it.
EMAYL has no server, and nobody who makes EMAYL receives anything, so **you run that small piece yourself**.
This folder is it: one file, `worker.js`, for [Cloudflare Workers](https://workers.cloudflare.com/) (their free plan is
enough for personal use).

## What it keeps, and what it does not

- Keeps, for 90 days: for each tracked message, the time of the first and the latest fetch, how many fetches, and whether
  every fetch looked automatic (a provider loading pictures for the reader).
- Does not keep: internet addresses, locations, browser names, or anything about who the reader is.
- Cloudflare itself, as the host, sees normal connection details in its own records; read their terms.
- Treat the result as a hint. Mail programs that block pictures report nothing. Some providers (for example Apple Mail with
  privacy protection) load pictures for the reader, which looks like an opening although nobody looked. Opening your own sent
  copy in another program that loads pictures counts too. One message has one token, so with several recipients it cannot say
  who opened it.
- The message tells its reader about the picture in a visible sentence. People in some countries must agree to such tracking
  in advance; whether you may use it for a given recipient is your responsibility.

## Setting it up (about ten minutes, once)

The Cloudflare dashboard changes now and then, so the names below may differ a little.

1. Make a free Cloudflare account and open **Workers & Pages**. Create a Worker and paste the whole of `worker.js` in
   place of the sample code. Deploy it. Note its address, which looks like `https://something.your-name.workers.dev`.
2. Create a **KV namespace** (any name) and bind it to the Worker with the **variable name `OPENS`**.
3. In EMAYL, open **Settings, Open notices (optional)**, paste the Worker's address and press **Save address**.
4. Press **Copy secret** in EMAYL. In the Worker's settings add a **secret** named `EMAYL_SECRET` and paste the value.
5. Write a message, switch on **Tell me when it is opened**, and send it to yourself at an address you read in a program
   that loads pictures. After a few minutes (EMAYL asks every five minutes) the sent message shows what was reported.

If you ever want it gone: press **Remove** in EMAYL and delete the Worker. Messages already sent keep their picture, which
then reports to nothing you can read.

## Checking the relay itself

`node --test relay/worker.test.js` runs its tests (Node 20 or newer). They use a fake storage and the same sample values the
program's own tests use, so a change on either side that breaks how tokens are signed is caught.
