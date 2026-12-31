import { useMemo, useState } from "react";
import { PromptCard, stageSays } from "../components/Connecting";
import { Cursor } from "../components/Cursor";
import { ask } from "../components/Overlays";
import { Acts, Page } from "../components/Page";
import { Button, Check, cx } from "../components/ui";
import { accessKey, callIt, check, inOrder, mine, removeKey, reportOf, seenOn } from "../lib/access";
import { ago, date, list, plural } from "../lib/format";
import { address, byUse, defaultProfile, speaksSsh } from "../lib/hosts";
import { COMPUTER } from "../lib/platform";
import { type Task, choose, liveHosts, set, useStore } from "../lib/store";
import { stop } from "../lib/tasks";
import type { Access as Report, Holder, Host } from "../lib/types";
import { keyType } from "./Keys";

const LONG_AGO = 90 * 86_400_000;
/** Inside a sentence, where names of days and months keep their capital. */
const soft = (s: string) => s.replace(/^(Just|Yesterday)/, (w) => w.toLowerCase());
const working = (t?: Task) => !!t && t.state !== "ended";
const failed = (t?: Task) => (t?.state === "ended" && t.error && t.error.code !== "cancelled" ? t.error : null);

export function Access() {
  const snap = useStore((s) => s.snap)!;
  const tabs = useStore((s) => s.tabs);
  const tasks = useStore((s) => s.tasks);
  const picked = useStore((s) => s.chosen.access);
  const [text, setText] = useState("");
  const live = useMemo(() => liveHosts(tabs), [tabs]);
  const hosts = useMemo(() => snap.hosts.filter(speaksSsh).sort(byUse), [snap.hosts]);
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  // A person's name finds every server they can get in to.
  const shown = hosts.filter((h) => {
    const found = reportOf(h, snap.access)?.keys.map((k) => `${callIt(k, snap.keys)} ${k.comment}`) ?? [];
    return words.every((w) => [h.name, address(defaultProfile(h)), ...found].join("\n").toLowerCase().includes(w));
  });
  const current = shown.find((h) => h.id === picked) ?? shown[0];
  const asking = hosts.filter((h) => h.id !== current?.id && tasks[accessKey(h.id)]?.prompts.length);
  const busy = hosts.some((h) => working(tasks[accessKey(h.id)]));
  return (
    <Page
      label="Servers"
      wide
      groups={[{
        id: "servers",
        names: shown.map((h) => {
          const r = reportOf(h, snap.access);
          const t = tasks[accessKey(h.id)];
          const others = r?.keys.filter((k) => !mine(k, snap.keys)).length ?? 0;
          const says = !r ? "Not checked yet" : r.keys.length ? plural(r.keys.length, "key") : "No keys";
          return {
            id: h.id, name: h.name, says, cord: snap.keys.find((k) => k.id === defaultProfile(h).keyId)?.cord,
            state: working(t) ? "busy" : failed(t) ? "failed" : live[h.id] ? "live" : "idle",
            note: says,
            more: t?.prompts.length ? <strong>Needs you</strong> : working(t) ? "Looking" : failed(t) ? <span className="bad">Could not look</span> : r && (others ? `${others} not yours` : "All yours"),
          };
        }),
      }]}
      rows={hosts.length}
      every={hosts.map((h) => h.name)}
      picked={picked === current?.id}
      chosen={current?.id}
      onChoose={(id) => choose("access", id)}
      onOpen={(id) => void check(hosts.filter((h) => h.id === id && !working(tasks[accessKey(id)])))}
      find={hosts.length ? { value: text, set: setText, placeholder: "Type to find a server or a key" } : undefined}
      panel={current && <Details key={current.id} h={current} r={reportOf(current, snap.access)} t={tasks[accessKey(current.id)]} find={words} />}
      empty={
        !hosts.length ? (
          <div className="nothing">
            <h1>No servers yet</h1>
            <p>Add a host first. Then you can see here whose keys open it, and take old ones away.</p>
            <div className="row"><Button tone="primary" onClick={() => set({ sheet: { host: null } })}>New host</Button></div>
          </div>
        ) : !shown.length ? (
          <div className="nothing"><h1>Nothing matches</h1><p>Servers you have not checked yet are found by their own name only.</p><div className="row"><Button onClick={() => setText("")}>Clear search</Button></div></div>
        ) : undefined
      }
      foot={hosts.length > 0 && <>
        {asking[0] && <button type="button" className="strong" onClick={() => { setText(""); choose("access", asking[0].id); }}>{asking.length > 1 ? `${asking.length} servers need you` : `${asking[0].name} needs you`}</button>}
        <button type="button" className="strong" disabled={busy} onClick={() => void check(shown)}>{busy && <span className="spinner" aria-hidden />}{shown.length < hosts.length ? `Check these ${shown.length}` : "Check all"}</button>
      </>}
    />
  );
}

function Details({ h, r, t, find }: { h: Host; r?: Report; t?: Task; find: string[] }) {
  const { keys } = useStore((s) => s.snap)!;
  const p = defaultProfile(h);
  const error = failed(t);
  const own = r?.keys.filter((k) => mine(k, keys)).length ?? 0;
  return (
    <>
      <Acts>
        {working(t) ? <Button onClick={() => stop(accessKey(h.id))}>Stop</Button> : <Button tone="primary" onClick={() => void check([h])}>{r ? "Check again" : "Check who can get in"}</Button>}
        {working(t) ? <span className="installing" role="status"><span className="spinner" aria-hidden /> {t!.stage?.stage === "openingShell" || t!.state === "on" ? "Reading the keys" : stageSays(t!.stage?.stage ?? "resolving", false)}</span> : r && <span className="checked">Checked {soft(ago(r.checkedAt))}</span>}
      </Acts>
      {t?.prompts[0] && <PromptCard key={t.prompts[0].id} id={t.prompts[0].id} q={t.prompts[0].question} keys={keys} />}
      {error && <div className="failure" role="alert"><h3>{error.message}</h3>{error.hint && <p>{error.hint}</p>}</div>}
      {!r ? (
        !working(t) && !error && <p>See every key that opens <strong>{p.username}</strong> on this server, which ones are yours, and when each was last used.</p>
      ) : (
        <>
          <p>{r.keys.length ? <>{plural(r.keys.length, "key")} {r.keys.length === 1 ? "opens" : "open"} <strong>{p.username}</strong> on {h.name}. {own === r.keys.length ? (own === 1 ? "It is yours." : "All of them are yours.") : own ? `${own} ${own === 1 ? "is" : "are"} yours.` : "None of them is yours."}</> : <>No key opens <strong>{p.username}</strong> on {h.name}.</>}</p>
          {r.keys.length > 0 && (
            <ul className="holders" aria-label={`Keys on ${h.name}`}>
              {inOrder(r.keys, keys).map((k) => <Row key={k.line} k={k} h={h} r={r} busy={working(t)} found={find.some((w) => `${callIt(k, keys)} ${k.comment}`.toLowerCase().includes(w))} />)}
            </ul>
          )}
          {r.elsewhere.length > 0 && (
            <div className="failure">
              <h3 className="plain-head">This server looks for keys in other places too</h3>
              <p>Those are not shown here. Its settings say:</p>
              {r.elsewhere.map((x) => <p key={x}><code>{x}</code></p>)}
            </div>
          )}
          <p className="aside">This is the list of {p.username} alone. Other accounts on {h.name} have their own, passwords may work as well, and whoever runs the server can always get in.</p>
        </>
      )}
    </>
  );
}

/** When it was last used, as far as the server lets on. */
function used(k: Holder, r: Report): string {
  if (k.lastUsed) return `Last used ${date(k.lastUsed)}${k.lastFrom ? ` from ${k.lastFrom}` : ""}`;
  return r.logSince ? `Not used since ${date(r.logSince)}` : "";
}

function Row({ k, h, r, busy, found }: { k: Holder; h: Host; r: Report; busy: boolean; found: boolean }) {
  const { keys, hosts, access } = useStore((s) => s.snap)!;
  const own = mine(k, keys);
  const name = callIt(k, keys);
  const inUse = r.used === k.fingerprint || h.profiles.some((p) => p.auth === "key" && p.keyId === own?.id && own);
  const quiet = !inUse && !!r.logSince && Date.now() - (k.lastUsed ?? r.logSince) > LONG_AGO;
  const elsewhere = seenOn(k.fingerprint, hosts, access).filter((x) => x.id !== h.id && !(own && x.profiles.some((p) => p.auth === "key" && p.keyId === own.id)));
  const facts = [k.authority ? "Vouches for others" : keyType(k), own && k.comment && k.comment !== own.name ? k.comment : ""].filter(Boolean);
  const last = inUse ? "" : used(k, r);
  const remove = () => {
    let everywhere = false;
    ask({
      title: `Remove ${name} from ${h.name}?`,
      body: (
        <>
          <p>{k.authority ? "The certificates it has signed will no longer open" : own ? "This key will no longer open" : "Whoever has this key can no longer sign in as"} {defaultProfile(h).username}. Sessions that are already open stay open.{own && ` Its files stay on your ${COMPUTER}.`}</p>
          <p><code>{k.fingerprint}</code></p>
          {elsewhere.length > 0 && <Everywhere names={elsewhere.map((x) => x.name)} onChange={(on) => { everywhere = on; }} />}
        </>
      ),
      action: "Remove key",
      danger: true,
      run: () => removeKey(k, name, everywhere ? [h, ...elsewhere] : [h]),
    });
  };
  return (
    <li className={cx(found && "found")}>
      <div className="grow">
        <strong title={k.fingerprint}>{name}{own && <Cursor cord={own.cord} state="live" />}</strong>
        <small>{facts.join(", ")}</small>
        {last && <small className={cx(quiet && "stands-out")}>{last}</small>}
        {k.limits && !/^cert-authority$/i.test(k.limits) && <small>Only with <code>{k.limits}</code></small>}
      </div>
      {inUse ? <small>In use</small> : <button type="button" className="link" disabled={busy} aria-label={`Remove ${name}`} onClick={remove}>Remove</button>}
    </li>
  );
}

function Everywhere({ names, onChange }: { names: string[]; onChange: (on: boolean) => void }) {
  const [on, setOn] = useState(false);
  return <div className="checks"><Check checked={on} onChange={(v) => { setOn(v); onChange(v); }}>Also remove it from {list(names)}<small>It was on {names.length === 1 ? "that server" : "those servers"} the last time you checked.</small></Check></div>;
}
