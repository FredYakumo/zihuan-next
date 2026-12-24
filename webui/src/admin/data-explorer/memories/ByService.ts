import type { ServiceWithRuntime } from "../../../api/client";
import type { ExplorerLibrary } from "../shared/useExplorer";

export interface ByServiceProps {
    services: ServiceWithRuntime[];
    rows: ExplorerLibrary[];
    loading: boolean;
}
