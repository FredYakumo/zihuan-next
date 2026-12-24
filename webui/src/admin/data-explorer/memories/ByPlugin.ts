import { ref } from "vue";
import { useRouter } from "vue-router";
import type { ExplorerLibrary } from "../shared/useExplorer";

export interface ByPluginProps {
    rows: ExplorerLibrary[];
    plugins: string[];
    loading: boolean;
}

export interface ByPluginEmit {
    (event: "refresh"): void;
    (event: "refresh-row", row: ExplorerLibrary): void;
}

export function useMemoriesByPlugin(_props: ByPluginProps, emit: ByPluginEmit) {
    const router = useRouter();
    const query = ref("");

    function refresh() {
        emit("refresh");
    }

    function onRefreshRow(row: ExplorerLibrary) {
        emit("refresh-row", row);
    }

    function open(id: string) {
        void router.push(`/data-explorer/memories/library/${encodeURIComponent(id)}`);
    }

    return { query, refresh, onRefreshRow, open };
}
