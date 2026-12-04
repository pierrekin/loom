using UnrealBuildTool;

public class LoomDev : ModuleRules
{
	public LoomDev(ReadOnlyTargetRules Target) : base(Target)
	{
		PCHUsage = PCHUsageMode.UseExplicitOrSharedPCHs;
		PublicDependencyModuleNames.AddRange(new[] { "Core", "CoreUObject", "Engine" });
		PrivateDependencyModuleNames.AddRange(new[] { "UnrealEd", "BlueprintGraph", "Kismet", "Json", "AssetRegistry", "Niagara", "NiagaraCore", "NiagaraEditor" });
	}
}
