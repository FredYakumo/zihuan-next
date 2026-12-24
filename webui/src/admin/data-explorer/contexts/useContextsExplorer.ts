import { system } from "../../../api/client";
import { serviceCapabilities } from "../useDataExplorer";
import { useExplorer } from "../shared/useExplorer";

async function load() {
    const all = await system.services.list();
    const services = all.filter((item) => serviceCapabilities(item).includes("contexts"));
    const rows = services.map((item) => ({
        id: item.config_id,
        name: item.name,
        type: "QQ Chat",
        enabled: true,
        owners: [],
        plugins: [],
    }));
    return { services, rows };
}

export function useContextsExplorer() {
    return useExplorer("contexts", load);
}
