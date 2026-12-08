import type { KerndClient } from "client";

interface TopicEntry {
  count: number;
  unsubscribe: () => void;
}

const topicsByClient = new WeakMap<KerndClient, Map<string, TopicEntry>>();

/**
 * Ref-counted `subscribe(topic)`: the client drops a topic on the first
 * unsubscribe, so views that share `system` or `feature:<id>` go through here.
 */
export function acquireTopic(client: KerndClient, topic: string): () => void {
  let map = topicsByClient.get(client);
  if (map === undefined) {
    map = new Map();
    topicsByClient.set(client, map);
  }
  let entry = map.get(topic);
  if (entry === undefined) {
    entry = { count: 1, unsubscribe: client.subscribe(topic) };
    map.set(topic, entry);
  } else {
    entry.count += 1;
  }
  let released = false;
  return () => {
    if (released) {
      return;
    }
    released = true;
    const current = topicsByClient.get(client)?.get(topic);
    if (current === undefined) {
      return;
    }
    current.count -= 1;
    if (current.count <= 0) {
      topicsByClient.get(client)?.delete(topic);
      current.unsubscribe();
    }
  };
}
