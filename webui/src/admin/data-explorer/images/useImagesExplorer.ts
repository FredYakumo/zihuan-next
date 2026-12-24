import { system } from "../../../api/client";
import { serviceCapabilities } from "../useDataExplorer";
import { buildLibraryRows, useExplorer } from "../shared/useExplorer";

async function load() {
    const [all, connections] = await Promise.all([system.services.list(), system.connections.list()]);
    const services = all.filter((item) => serviceCapabilities(item).includes("images"));
    const rows = buildLibraryRows(all, services, connections, {
        capability: "images",
        kinds: ["weaviate", "elasticsearch"],
    });
    return { services, rows };
}

export function useImagesExplorer() {
    return useExplorer("images", load);
}
