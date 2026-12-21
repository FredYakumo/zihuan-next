import { computed, onBeforeUnmount, ref, watch } from "vue";
import { useRoute } from "vue-router";
import { explorer, system, type LibraryStats, type ServiceWithRuntime } from "../../api/client";
import { localMemory, serviceCapabilities, sourceId, type ServiceCapability } from "./useDataExplorer";

interface Library {
  id: string;
  name: string;
  type: string;
  owners: string[];
  plugins: string[];
  pluginServices?: Map<string, string[]>;
  enabled: boolean;
  stats?: LibraryStats;
  failed?: boolean;
}

export function useServiceDataExplorer() {
  const route = useRoute();
  const capability = computed(() => route.params.capability as ServiceCapability);
  const title = computed(() => ({ messages: "聊天记录", memories: "记忆", images: "图片库", contexts: "上下文" })[capability.value]);
  const contexts = computed(() => capability.value === "contexts");
  const services = ref<ServiceWithRuntime[]>([]);
  const rows = ref<Library[]>([]);
  const tab = ref("overview");
  const query = ref("");
  const selected = ref("");
  const plugin = ref("");
  const loading = ref(false);
  const error = ref("");
  const plugins = computed(() => [...new Set(rows.value.flatMap(row => row.plugins))]);
  const matches = (text: string) => text.toLowerCase().includes(query.value.trim().toLowerCase());
  const filtered = computed(() => rows.value.filter(row =>
    (tab.value !== "plugins" || row.plugins.includes(plugin.value)) &&
    matches([row.name, row.id, ...row.owners, ...row.plugins].join(" "))));
  const choices = computed(() => services.value.filter(item => matches(item.name + " " + item.config_id)));
  const active = computed(() => choices.value.find(item => item.config_id === selected.value) ?? choices.value[0]);
  const current = computed(() => active.value && rows.value.find(row => row.id === sourceId(active.value!, capability.value)));
  const ready = computed(() => rows.value.filter(row => row.stats));
  const total = computed(() => ready.value.reduce((sum, row) => sum + row.stats!.total, 0));
  let generation = 0;

  async function refreshRow(row: Library) {
    row.failed = false;
    row.stats = undefined;
    try {
      row.stats = await explorer.libraryStats(row.id, capability.value);
    } catch {
      row.failed = true;
    }
  }

  async function refresh() {
    const run = ++generation;
    loading.value = true;
    error.value = "";
    try {
      const [all, connections] = await Promise.all([system.services.list(), contexts.value ? [] as import("../../api/client").ConnectionConfig[] : system.connections.list()]);
      if (run !== generation) return;
      services.value = all.filter(item => serviceCapabilities(item).includes(capability.value));
      const kinds = capability.value === "messages" ? ["mysql", "sqlite"] : ["weaviate", "elasticsearch"];
      if (capability.value === "memories") connections.push(localMemory);
      const tools = all.flatMap(service => service.tools ?? []).map(tool => tool.tool_type);
      rows.value = contexts.value ? services.value.map(item => ({
        id: item.config_id, name: item.name, type: "QQ Chat", enabled: true, owners: [], plugins: [],
      })) : connections.filter(item => item === localMemory || kinds.includes(item.kind.type)).map(item => {
        const owners = services.value.filter(service => sourceId(service, capability.value) === item.config_id);

        const plugins = tools.filter(tool => typeof tool.plugin === "string" &&
          [tool.connection_id, tool.rdb_id, tool.retrieval_store_id].includes(item.config_id)).map(tool => String(tool.plugin));
        const pluginServices = new Map<string, string[]>();
        for (const owner of owners) {
          for (const tool of owner.tools ?? []) {
            const name = tool.tool_type.plugin;
            if (!tool.enabled || tool.tool_type.type !== "plugin" || typeof name !== "string" || plugins.includes(name)) continue;
            const names = pluginServices.get(name) ?? [];
            if (!names.includes(owner.name)) names.push(owner.name);
            pluginServices.set(name, names);
          }
        }
        return { id: item.config_id, name: item.name, type: item.kind.type, enabled: item.enabled,
          owners: owners.map(owner => owner.name), pluginServices, plugins: [...new Set([...plugins, ...pluginServices.keys()])] };
      });
      if (!plugins.value.includes(plugin.value)) plugin.value = plugins.value[0] ?? "";
      if (!plugin.value && tab.value === "plugins") tab.value = "overview";
      const queue = rows.value.filter(row => row.enabled);
      await Promise.all(Array.from({ length: 4 }, async () => {
        while (run === generation && queue.length) await refreshRow(queue.shift()!);
      }));
    } catch (reason) {
      error.value = String(reason);
    } finally {
      if (run === generation) loading.value = false;
    }
  }

  watch(tab, () => { query.value = ""; });
  watch(capability, kind => {
    if (!kind) return;
    tab.value = "overview";
    query.value = "";
    selected.value = "";
    rows.value = [];
    services.value = [];
    void refresh();
  }, { immediate: true });
  onBeforeUnmount(() => { generation++; });
  return { capability, title, contexts, services, rows, tab, query, selected, plugin, plugins, loading, error,
    filtered, choices, active, current, ready, total, refresh, refreshRow };
}
