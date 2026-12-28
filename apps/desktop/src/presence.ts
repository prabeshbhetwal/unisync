import type { PeerDto } from "./types";

/** Says which of the person's other devices can be reached. This device never counts as one. */
export function describeOtherDevices(peers: readonly PeerDto[]): { online: number; total: number; label: string } {
  const others = peers.filter(peer => !peer.is_self);
  const online = others.filter(peer => peer.connected).length;
  const total = others.length;
  const label = total === 0 ? "Only this device"
    : total === 1 ? `${others[0].device_name} ${online ? "online" : "offline"}`
    : online === 0 ? `${total} other devices offline`
    : online === total ? `${total} other devices online`
    : `${online} of ${total} other devices online`;
  return { online, total, label };
}
