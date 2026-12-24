import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { explorer, type ConnectionConfig, type LibraryStats, type ServiceWithRuntime } from "../../../api/client";
import { localMemory, sourceId, type ServiceCapability } from "../useDataExplorer";

export interface ExplorerLibrary {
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

export interface ExplorerData {
    services: ServiceWithRuntime[];
    rows: ExplorerLibrary[];
}

export interface LibraryRowsOptions {
    capability: ServiceCapability;
    kinds: string[];
    includeLocalMemory?: boolean;
}

export function buildLibraryRows(
    all: ServiceWithRuntime[],
    services: ServiceWithRuntime[],
    connections: ConnectionConfig[],
    options: LibraryRowsOptions,
): ExplorerLibrary[] {
    const pool = options.includeLocalMemory ? [...connections, localMemory] : connections;
    const tools = all.flatMap((service) => service.tools ?? []).map((tool) => tool.tool_type);
    return pool
        .filter((item) => item === localMemory || options.kinds.includes(item.kind.type))
        .map((item) => {
            const owners = services.filter((service) => sourceId(service, options.capability) === item.config_id);
            const plugins = tools
                .filter(
                    (tool) =>
                        typeof tool.plugin === "string" &&
                        [tool.connection_id, tool.rdb_id, tool.retrieval_store_id].includes(item.config_id),
                )
                .map((tool) => String(tool.plugin));
            const pluginServices = new Map<string, string[]>();
            for (const owner of owners) {
                for (const tool of owner.tools ?? []) {
                    const name = tool.tool_type.plugin;
                    if (
                        !tool.enabled ||
                        tool.tool_type.type !== "plugin" ||
                        typeof name !== "string" ||
                        plugins.includes(name)
                    ) {
                        continue;
                    }
                    const names = pluginServices.get(name) ?? [];
                    if (!names.includes(owner.name)) names.push(owner.name);
                    pluginServices.set(name, names);
                }
            }
            return {
                id: item.config_id,
                name: item.name,
                type: item.kind.type,
                enabled: item.enabled,
                owners: owners.map((owner) => owner.name),
                pluginServices,
                plugins: [...new Set([...plugins, ...pluginServices.keys()])],
            };
        });
}

export function useExplorer(capability: ServiceCapability, load: () => Promise<ExplorerData>) {
    const services = ref<ServiceWithRuntime[]>([]);
    const rows = ref<ExplorerLibrary[]>([]);
    const loading = ref(false);
    const error = ref("");
    const plugins = computed(() => [...new Set(rows.value.flatMap((row) => row.plugins))]);
    const ready = computed(() => rows.value.filter((row) => row.stats));
    const total = computed(() => ready.value.reduce((sum, row) => sum + row.stats!.total, 0));
    let generation = 0;

    async function refreshRow(row: ExplorerLibrary) {
        row.failed = false;
        row.stats = undefined;
        try {
            row.stats = await explorer.libraryStats(row.id, capability);
        } catch {
            row.failed = true;
        }
    }

    async function refresh() {
        const run = ++generation;
        loading.value = true;
        error.value = "";
        try {
            const data = await load();
            if (run !== generation) return;
            services.value = data.services;
            rows.value = data.rows;
            const queue = rows.value.filter((row) => row.enabled);
            await Promise.all(
                Array.from({ length: 4 }, async () => {
                    while (run === generation && queue.length) await refreshRow(queue.shift()!);
                }),
            );
        } catch (reason) {
            error.value = String(reason);
        } finally {
            if (run === generation) loading.value = false;
        }
    }

    onMounted(() => void refresh());
    onBeforeUnmount(() => {
        generation++;
    });
    return { services, rows, loading, error, plugins, ready, total, refresh, refreshRow };
}
