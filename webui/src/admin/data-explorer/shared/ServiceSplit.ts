import type { ServiceWithRuntime } from "../../../api/client";
import type { ServiceCapability } from "../useDataExplorer";
import type { ExplorerLibrary } from "./useExplorer";
import { useServiceChoices } from "./useServiceChoices";

export interface ServiceSplitProps {
    capability: ServiceCapability;
    services: ServiceWithRuntime[];
    rows?: ExplorerLibrary[];
    loading: boolean;
}

export function useServiceSplit(props: ServiceSplitProps) {
    return useServiceChoices(
        () => props.services,
        props.capability,
        () => props.rows ?? [],
    );
}
