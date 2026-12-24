import { computed, ref } from "vue";
import type { ServiceWithRuntime } from "../../../api/client";
import { sourceId, type ServiceCapability } from "../useDataExplorer";
import type { ExplorerLibrary } from "./useExplorer";

export function useServiceChoices(
    services: () => ServiceWithRuntime[],
    capability: ServiceCapability,
    rows?: () => ExplorerLibrary[],
) {
    const query = ref("");
    const selected = ref("");
    const matches = (text: string) => text.toLowerCase().includes(query.value.trim().toLowerCase());
    const choices = computed(() => services().filter((item) => matches(item.name + " " + item.config_id)));
    const active = computed(() => choices.value.find((item) => item.config_id === selected.value) ?? choices.value[0]);
    const current = computed(
        () => active.value && rows?.().find((row) => row.id === sourceId(active.value!, capability)),
    );
    return { query, selected, choices, active, current };
}
