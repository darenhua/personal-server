import { useHub, type HubEvent } from './useHub'
import './App.css'

function formatUptime(s: number) {
  const d = Math.floor(s / 86400)
  const h = Math.floor((s % 86400) / 3600)
  const m = Math.floor((s % 3600) / 60)
  return d ? `${d}d ${h}h` : h ? `${h}h ${m}m` : `${m}m ${s % 60}s`
}

function EventRow({ ev }: { ev: HubEvent }) {
  const time = new Date(ev.received_at_ms).toLocaleTimeString()
  return (
    <li className="event">
      <div className="event-head">
        <span className={`tag tag-${ev.kind}`}>{ev.kind}</span>
        <span className="source">{ev.source}</span>
        <span className="time">{time}</span>
      </div>
      <pre>{JSON.stringify(ev.payload, null, 2)}</pre>
    </li>
  )
}

export default function App() {
  const { events, link, health } = useHub()

  return (
    <main>
      <header>
        <h1>Hub</h1>
        <div className="status">
          <Pill label="Live feed" state={link === 'open' ? 'ok' : 'warn'} text={link} />
          <Pill
            label="Upstream"
            state={health?.upstream === 'connected' ? 'ok' : health?.upstream === 'disabled' ? 'off' : 'warn'}
            text={health?.upstream ?? '—'}
          />
          <Pill label="Uptime" state="off" text={health ? formatUptime(health.uptime_s) : '—'} />
          <Pill label="Version" state="off" text={health?.version ?? '—'} />
        </div>
      </header>

      <section>
        <h2>Events</h2>
        {events.length === 0 ? (
          <p className="empty">
            Waiting for events. Send a test webhook:
            <code>curl -X POST -H 'X-Hook-Secret: …' -d '{"{"}"hello":"world"{"}"}' {location.origin}/hooks/test</code>
          </p>
        ) : (
          <ul className="events">
            {events.map((ev) => (
              <EventRow key={ev.id} ev={ev} />
            ))}
          </ul>
        )}
      </section>
    </main>
  )
}

function Pill({ label, state, text }: { label: string; state: 'ok' | 'warn' | 'off'; text: string }) {
  return (
    <div className={`pill pill-${state}`}>
      <span className="pill-label">{label}</span>
      <span className="pill-text">{text}</span>
    </div>
  )
}
