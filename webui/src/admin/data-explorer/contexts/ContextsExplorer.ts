import { computed, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { useContextsExplorer } from "./useContextsExplorer";

export function useContextsExplorerPage() {
    const router = useRouter();
    const { services, rows, loading, error, ready, total, refresh, refreshRow } = useContextsExplorer();
    const tab = ref("overview");
    const query = ref("");
    const totalTurns = computed(() => ready.value.reduce((sum, row) => sum + (row.stats?.turns ?? 0), 0));
    const totalTokens = computed(() => ready.value.reduce((sum, row) => sum + (row.stats?.tokens ?? 0), 0));

    watch(tab, () => {
        query.value = "";
    });

    function setQuery(value: string) {
        query.value = value;
    }

    function open(id: string) {
        void router.push(`/data-explorer/${encodeURIComponent(id)}/contexts`);
    }

    return {
        services,
        rows,
        loading,
        error,
        ready,
        total,
        totalTurns,
        totalTokens,
        refresh,
        refreshRow,
        tab,
        query,
        setQuery,
        open,
    };
}
