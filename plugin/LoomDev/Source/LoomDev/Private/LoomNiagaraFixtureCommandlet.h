#pragma once

#include "Commandlets/Commandlet.h"
#include "LoomNiagaraFixtureCommandlet.generated.h"

/**
 * UnrealEditor-Cmd <project> -run=LoomNiagaraFixture -system=<package> -report=<report.json>
 * Makes a Niagara system at the package, as the editor's New Niagara System does, with one user
 * parameter, User.Curve, a curve data interface, for a test of a component that overrides it.
 * The editor's scripting cannot add a user parameter, so this does.
 */
UCLASS()
class ULoomNiagaraFixtureCommandlet : public UCommandlet
{
	GENERATED_BODY()

public:
	virtual int32 Main(const FString& Params) override;
};
