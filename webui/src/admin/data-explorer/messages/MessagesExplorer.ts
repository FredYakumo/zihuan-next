import { ref, watch } from "vue";
import { useRouter } from "vue-router";
import { useMessagesExplorer } from "./useMessagesExplorer";

export function useMessagesExplorerPage() {
    const router = useRouter();
    const { services, rows, loading, error, plugins, ready, total, refresh, refreshRow } = useMessagesExplorer();
    const tab = ref("overview");
    const query = ref("");

    watch(tab, () => {
        query.value = "";
    });
    watch(plugins, (list) => {
        if (tab.value === "plugins" && !list.length) tab.value = "overview";
    });

    function setQuery(value: string) {
        query.value = value;
    }

    function open(id: string) {
        void router.push(`/data-explorer/messages/library/${encodeURIComponent(id)}`);
    }

    return { services, rows, loading, error, plugins, ready, total, refresh, refreshRow, tab, query, setQuery, open };
}
