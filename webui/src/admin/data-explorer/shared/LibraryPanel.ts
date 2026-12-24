import { computed, ref, watch, type Ref } from "vue";
import type { ServiceCapability } from "../useDataExplorer";
import type { ExplorerLibrary } from "./useExplorer";

export interface LibraryPanelProps {
    capability: ServiceCapability;
    rows: ExplorerLibrary[];
    loading: boolean;
    plugins?: string[];
}

export interface LibraryPanelEmit {
    (event: "refresh"): void;
    (event: "refresh-row", row: ExplorerLibrary): void;
    (event: "open", id: string): void;
}

export function useLibraryPanel(props: LibraryPanelProps, emit: LibraryPanelEmit, query: Ref<string>) {
    const plugin = ref("");
    const contexts = computed(() => props.capability === "contexts");
    const showPlugins = computed(() => props.plugins !== undefined);
    const title = computed(() => (contexts.value ? "会话来源" : "库列表"));
    const matches = (text: string) => text.toLowerCase().includes(query.value.trim().toLowerCase());
    const filtered = computed(() =>
        props.rows.filter(
            (row) =>
                (!showPlugins.value || row.plugins.includes(plugin.value)) &&
                matches([row.name, row.id, ...row.owners, ...row.plugins].join(" ")),
        ),
    );

    watch(
        () => props.plugins,
        (list) => {
            if (!list?.includes(plugin.value)) plugin.value = list?.[0] ?? "";
        },
        { immediate: true },
    );

    function formatTime(value?: string | null) {
        if (!value) return "—";
        const date = new Date(value);
        return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
    }

    function latestLabel(row: ExplorerLibrary) {
        if (props.capability === "images" && row.stats?.total && !row.stats.latest) return "历史记录无时间";
        return formatTime(row.stats?.latest);
    }

    function pluginLabel(row: ExplorerLibrary, name: string) {
        const services = row.pluginServices?.get(name);
        return services ? `${name}(${services.join("、")} 关联)` : name;
    }

    function contextStats(row: ExplorerLibrary) {
        const turns = row.stats?.turns?.toLocaleString() ?? "—";
        const tokens = row.stats?.tokens?.toLocaleString() ?? "—";
        return `${turns} / ${tokens}`;
    }

    function refresh() {
        emit("refresh");
    }

    function refreshRow(row: ExplorerLibrary) {
        emit("refresh-row", row);
    }

    function open(id: string) {
        emit("open", id);
    }

    return {
        plugin,
        contexts,
        showPlugins,
        title,
        filtered,
        latestLabel,
        pluginLabel,
        contextStats,
        refresh,
        refreshRow,
        open,
    };
}
