import { useEffect, useRef, useState } from 'react'

export type HubEvent = {
  kind: 'hello' | 'webhook' | 'upstream' | string
  source: string
  received_at_ms: number
  payload: unknown
  /** client-side id for React lists */
  id?: number
}

export type Health = {
  status: string
  version: string
  uptime_s: number
  ws_clients: number
  upstream: 'connected' | 'connecting' | 'disabled'
}

export type LinkState = 'connecting' | 'open' | 'closed'

const MAX_EVENTS = 100 // cap so a kiosk running for months never grows memory

/** Live connection to the hub: WebSocket events + periodic health polling. */
export function useHub() {
  const [events, setEvents] = useState<HubEvent[]>([])
  const [link, setLink] = useState<LinkState>('connecting')
  const [health, setHealth] = useState<Health | null>(null)
  const retry = useRef(1000)
  const nextId = useRef(0)

  useEffect(() => {
    let ws: WebSocket | null = null
    let timer: number | undefined
    let stopped = false

    const connect = () => {
      setLink('connecting')
      const proto = location.protocol === 'https:' ? 'wss' : 'ws'
      ws = new WebSocket(`${proto}://${location.host}/ws`)
      ws.onopen = () => {
        retry.current = 1000
        setLink('open')
      }
      ws.onmessage = (msg) => {
        const ev = JSON.parse(msg.data) as HubEvent
        if (ev.kind === 'hello') return
        ev.id = nextId.current++
        setEvents((prev) => [ev, ...prev].slice(0, MAX_EVENTS))
      }
      ws.onclose = () => {
        setLink('closed')
        if (stopped) return
        timer = window.setTimeout(connect, retry.current)
        retry.current = Math.min(retry.current * 2, 30000)
      }
    }
    connect()
    return () => {
      stopped = true
      window.clearTimeout(timer)
      ws?.close()
    }
  }, [])

  useEffect(() => {
    const load = () =>
      fetch('/api/health')
        .then((r) => r.json() as Promise<Health>)
        .then(setHealth)
        .catch(() => setHealth(null))
    load()
    const id = window.setInterval(load, 5000)
    return () => window.clearInterval(id)
  }, [])

  return { events, link, health }
}
