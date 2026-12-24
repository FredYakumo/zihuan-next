import { system } from "../../../api/client";
import { serviceCapabilities } from "../useDataExplorer";
import { buildLibraryRows, useExplorer } from "../shared/useExplorer";

async function load() {
    const [all, connections] = await Promise.all([system.services.list(), system.connections.list()]);
    const services = all.filter((item) => serviceCapabilities(item).includes("memories"));
    const rows = buildLibraryRows(all, services, connections, {
        capability: "memories",
        kinds: ["weaviate", "elasticsearch"],
        includeLocalMemory: true,
    });
    return { services, rows };
}

export function useMemoriesExplorer() {
    return useExplorer("memories", load);
}
