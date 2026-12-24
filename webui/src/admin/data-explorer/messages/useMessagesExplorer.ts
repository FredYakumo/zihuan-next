import { system } from "../../../api/client";
import { serviceCapabilities } from "../useDataExplorer";
import { buildLibraryRows, useExplorer } from "../shared/useExplorer";

async function load() {
    const [all, connections] = await Promise.all([system.services.list(), system.connections.list()]);
    const services = all.filter((item) => serviceCapabilities(item).includes("messages"));
    const rows = buildLibraryRows(all, services, connections, { capability: "messages", kinds: ["mysql", "sqlite"] });
    return { services, rows };
}

export function useMessagesExplorer() {
    return useExplorer("messages", load);
}
