#include "LoomNiagaraFixtureCommandlet.h"

#include "Dom/JsonObject.h"
#include "Misc/FileHelper.h"
#include "Misc/PackageName.h"
#include "NiagaraDataInterfaceCurve.h"
#include "NiagaraSystem.h"
#include "NiagaraSystemFactoryNew.h"
#include "NiagaraTypes.h"
#include "Serialization/JsonSerializer.h"
#include "UObject/Package.h"
#include "UObject/SavePackage.h"

DEFINE_LOG_CATEGORY_STATIC(LogLoomNiagaraFixture, Log, All);

int32 ULoomNiagaraFixtureCommandlet::Main(const FString& Params)
{
	FString PackageName;
	FString OutPath;
	if (!FParse::Value(*Params, TEXT("system="), PackageName) || !FParse::Value(*Params, TEXT("report="), OutPath))
	{
		UE_LOG(LogLoomNiagaraFixture, Error, TEXT("LoomNiagaraFixture: usage: -run=LoomNiagaraFixture -system=<package> -report=<report.json>"));
		return 2;
	}
	const FString Name = FPackageName::GetShortName(PackageName);
	UPackage* Package = CreatePackage(*PackageName);
	UNiagaraSystem* System = NewObject<UNiagaraSystem>(Package, FName(Name), RF_Public | RF_Standalone | RF_Transactional);
	UNiagaraSystemFactoryNew::InitializeSystem(System, true);

	// A user parameter of a data interface's type is given an object of its own, as the editor's
	// user parameters panel gives one.
	const FNiagaraVariable Curve(FNiagaraTypeDefinition(UNiagaraDataInterfaceCurve::StaticClass()), TEXT("User.Curve"));
	System->GetExposedParameters().AddParameter(Curve, true, true);
	System->RequestCompile(false);
	System->WaitForCompilationComplete();

	FSavePackageArgs Args;
	Args.TopLevelFlags = RF_Public | RF_Standalone;
	const FString File = FPackageName::LongPackageNameToFilename(PackageName, FPackageName::GetAssetPackageExtension());
	if (!UPackage::SavePackage(Package, System, *File, Args))
	{
		UE_LOG(LogLoomNiagaraFixture, Error, TEXT("LoomNiagaraFixture: cannot save %s"), *File);
		return 1;
	}

	const TSharedRef<FJsonObject> Report = MakeShared<FJsonObject>();
	Report->SetStringField(TEXT("system"), System->GetPathName());
	FString Text;
	FJsonSerializer::Serialize(Report, TJsonWriterFactory<TCHAR, TCondensedJsonPrintPolicy<TCHAR>>::Create(&Text));
	if (!FFileHelper::SaveStringToFile(Text, *OutPath, FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM))
	{
		UE_LOG(LogLoomNiagaraFixture, Error, TEXT("LoomNiagaraFixture: cannot write %s"), *OutPath);
		return 1;
	}
	UE_LOG(LogLoomNiagaraFixture, Display, TEXT("LoomNiagaraFixture: ok, %s with User.Curve, report at %s"), *System->GetPathName(), *OutPath);
	return 0;
}
