#pragma once

#include "Commandlets/Commandlet.h"
#include "LoomInventoryCommandlet.generated.h"

/**
 * UnrealEditor-Cmd <project> -run=LoomInventory -report=<inventory.json>
 * Lists everything the editor offers that Loom may have to build or read back: every node kind with
 * the pins of each of its palette entries, every macro and every component class Add Component can
 * add, and every native property the engine can save.
 */
UCLASS()
class ULoomInventoryCommandlet : public UCommandlet
{
	GENERATED_BODY()

public:
	virtual int32 Main(const FString& Params) override;
};
