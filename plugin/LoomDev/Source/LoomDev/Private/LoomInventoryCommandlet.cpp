#include "LoomInventoryCommandlet.h"

#include "AssetRegistry/AssetRegistryModule.h"
#include "BlueprintActionDatabase.h"
#include "BlueprintEventNodeSpawner.h"
#include "BlueprintFieldNodeSpawner.h"
#include "BlueprintNodeSpawner.h"
#include "EdGraph/EdGraphNode.h"
#include "EdGraph/EdGraph.h"
#include "Engine/Blueprint.h"
#include "Engine/BlueprintGeneratedClass.h"
#include "GameFramework/Actor.h"
#include "K2Node_AddComponent.h"
#include "K2Node_MacroInstance.h"
#include "Kismet2/BlueprintEditorUtils.h"
#include "Kismet2/KismetEditorUtilities.h"
#include "K2Node.h"
#include "Misc/FileHelper.h"
#include "Serialization/JsonSerializer.h"
#include "StructUtils/UserDefinedStruct.h"
#include "UObject/UObjectIterator.h"
#include "UObject/UnrealType.h"

DEFINE_LOG_CATEGORY_STATIC(LogLoomInventory, Log, All);

namespace
{
	/** The module a native type is in, from its package, `/Script/<module>`. */
	FString ModuleOf(const UObject* Type)
	{
		FString Package = Type->GetOutermost()->GetName();
		Package.RemoveFromStart(TEXT("/Script/"));
		return Package;
	}

	FString PinType(const FEdGraphPinType& Type)
	{
		FString Text = Type.PinCategory.ToString();
		if (!Type.PinSubCategory.IsNone())
		{
			Text += TEXT(":") + Type.PinSubCategory.ToString();
		}
		if (Type.PinSubCategoryObject.IsValid())
		{
			Text += TEXT(":") + Type.PinSubCategoryObject->GetPathName();
		}
		switch (Type.ContainerType)
		{
		case EPinContainerType::Array: return FString::Printf(TEXT("array<%s>"), *Text);
		case EPinContainerType::Set: return FString::Printf(TEXT("set<%s>"), *Text);
		case EPinContainerType::Map: return FString::Printf(TEXT("map<%s,%s>"), *Text, *Type.PinValueType.TerminalCategory.ToString());
		default: return Text;
		}
	}

	TArray<TSharedPtr<FJsonValue>> Pins(const UEdGraphNode* Node)
	{
		TArray<TSharedPtr<FJsonValue>> Pins;
		for (const UEdGraphPin* Pin : Node->Pins)
		{
			const TSharedRef<FJsonObject> Out = MakeShared<FJsonObject>();
			Out->SetStringField(TEXT("name"), Pin->PinName.ToString());
			Out->SetStringField(TEXT("direction"), Pin->Direction == EGPD_Input ? TEXT("in") : TEXT("out"));
			Out->SetStringField(TEXT("type"), PinType(Pin->PinType));
			if (Pin->PinType.bIsReference) Out->SetBoolField(TEXT("reference"), true);
			if (Pin->bHidden) Out->SetBoolField(TEXT("hidden"), true);
			if (Pin->bAdvancedView) Out->SetBoolField(TEXT("advanced"), true);
			Pins.Add(MakeShared<FJsonValueObject>(Out));
		}
		return Pins;
	}

	FString Condensed(const TArray<TSharedPtr<FJsonValue>>& Values)
	{
		FString Text;
		FJsonSerializer::Serialize(Values, TJsonWriterFactory<TCHAR, TCondensedJsonPrintPolicy<TCHAR>>::Create(&Text));
		return Text;
	}

	/** One shape of a node kind's pins, and the palette entries that make it. */
	struct FVariant
	{
		TArray<TSharedPtr<FJsonValue>> Pins;
		int32 Entries = 0;
		/** The menu names of the first few entries. */
		TArray<FString> Examples;
	};

	struct FNodeKind
	{
		/** Palette entries for a function, a variable, a delegate or an event, whose pins are that
		 * field's signature, which the types already hold. */
		int32 FieldEntries = 0;
		/** Palette entries the editor made no template node for. */
		int32 Untemplated = 0;
		TMap<FString, FVariant> Variants;

		void Record(const UEdGraphNode* Node, const FString& Example)
		{
			TArray<TSharedPtr<FJsonValue>> Shape = Pins(Node);
			FVariant& Variant = Variants.FindOrAdd(Condensed(Shape));
			if (Variant.Entries++ == 0)
			{
				Variant.Pins = MoveTemp(Shape);
			}
			if (Variant.Examples.Num() < 10)
			{
				Variant.Examples.Add(Example);
			}
		}
	};

	/** What a node kind's palette holds besides its own entries: a macro or a component class each. */
	struct FExtra
	{
		/** Each macro's pins, by the macro graph's path. */
		TSharedRef<FJsonObject> Macros = MakeShared<FJsonObject>();
		/** The component classes Add Component can add. */
		TArray<TSharedPtr<FJsonValue>> Components;
	};

	TSharedRef<FJsonObject> Nodes(FExtra& Extra)
	{
		TMap<const UClass*, FNodeKind> Kinds;
		for (TObjectIterator<UClass> It; It; ++It)
		{
			if (It->IsChildOf(UK2Node::StaticClass()) && It->HasAnyClassFlags(CLASS_Native) && !It->HasAnyClassFlags(CLASS_Abstract))
			{
				Kinds.FindOrAdd(*It);
			}
		}

		FBlueprintActionDatabase& Database = FBlueprintActionDatabase::Get();
		Database.RefreshAll();
		for (const TPair<FObjectKey, FBlueprintActionDatabase::FActionList>& Entry : Database.GetAllActions())
		{
			for (const UBlueprintNodeSpawner* Spawner : Entry.Value)
			{
				if (!Spawner || !Spawner->NodeClass)
				{
					continue;
				}
				FNodeKind& Kind = Kinds.FindOrAdd(Spawner->NodeClass.Get());
				if (Spawner->IsA<UBlueprintFieldNodeSpawner>() || Spawner->IsA<UBlueprintEventNodeSpawner>())
				{
					++Kind.FieldEntries;
					continue;
				}
				// With no graph given, the editor makes a template in a Blueprint of a kind the node
				// fits, as it does for the palette's tooltips. A graph given must already fit it.
				UEdGraphNode* Template = Spawner->GetTemplateNode();
				if (!Template)
				{
					++Kind.Untemplated;
					continue;
				}
				// A template is made without its pins until something asks for them.
				if (Template->Pins.IsEmpty())
				{
					Template->AllocateDefaultPins();
				}
				Kind.Record(Template, Spawner->PrimeDefaultUiSpec().MenuName.ToString());
			}
		}

		// The palette leaves out two kinds of entry in a commandlet, which are made here as it
		// would make them, in a graph of an actor Blueprint of our own.
		UBlueprint* Blueprint = FKismetEditorUtilities::CreateBlueprint(AActor::StaticClass(), GetTransientPackage(), TEXT("LoomInventory"),
			BPTYPE_Normal, UBlueprint::StaticClass(), UBlueprintGeneratedClass::StaticClass());
		UEdGraph* Graph = FBlueprintEditorUtils::FindEventGraph(Blueprint);
		check(Graph);

		// Add Component, one entry per component class a Blueprint may add, which the editor lists
		// only on a tick.
		UFunction* AddComponent = FindFieldChecked<UFunction>(AActor::StaticClass(), UK2Node_AddComponent::GetAddComponentFunctionName());
		FNodeKind& AddComponents = Kinds.FindOrAdd(UK2Node_AddComponent::StaticClass());
		for (TObjectIterator<UClass> It; It; ++It)
		{
			UClass* Class = *It;
			if (!Class->IsChildOf(UActorComponent::StaticClass()) || !Class->HasAnyClassFlags(CLASS_Native)
				|| Class->HasAnyClassFlags(CLASS_Abstract | CLASS_Deprecated) || !Class->HasMetaData(TEXT("BlueprintSpawnableComponent")))
			{
				continue;
			}
			FGraphNodeCreator<UK2Node_AddComponent> Creator(*Graph);
			UK2Node_AddComponent* Node = Creator.CreateNode(false);
			Node->FunctionReference.SetFromField<UFunction>(AddComponent, true);
			Node->TemplateType = Class;
			Creator.Finalize();
			Node->ReconstructNode();
			AddComponents.Record(Node, Class->GetPathName());
			Extra.Components.Add(MakeShared<FJsonValueString>(Class->GetPathName()));
		}

		// Each macro of each macro library, which the palette lists only from a library it was
		// told of as it loaded, and a commandlet tells it of none.
		IAssetRegistry& Registry = FAssetRegistryModule::GetRegistry();
		Registry.SearchAllAssets(true);
		TArray<FAssetData> Blueprints;
		Registry.GetAssetsByClass(UBlueprint::StaticClass()->GetClassPathName(), Blueprints);
		FNodeKind& Macros = Kinds.FindOrAdd(UK2Node_MacroInstance::StaticClass());
		for (const FAssetData& Asset : Blueprints)
		{
			if (Asset.GetTagValueRef<FString>(FBlueprintTags::BlueprintType) != TEXT("BPTYPE_MacroLibrary"))
			{
				continue;
			}
			const UBlueprint* Library = Cast<UBlueprint>(Asset.GetAsset());
			for (UEdGraph* Macro : Library ? Library->MacroGraphs : TArray<TObjectPtr<UEdGraph>>())
			{
				FGraphNodeCreator<UK2Node_MacroInstance> Creator(*Graph);
				UK2Node_MacroInstance* Node = Creator.CreateNode(false);
				Node->SetMacroGraph(Macro);
				Creator.Finalize();
				Macros.Record(Node, Macro->GetPathName());
				Extra.Macros->SetArrayField(Macro->GetPathName(), Pins(Node));
			}
		}

		const TSharedRef<FJsonObject> Out = MakeShared<FJsonObject>();
		for (const TPair<const UClass*, FNodeKind>& Pair : Kinds)
		{
			const UClass* Class = Pair.Key;
			const FNodeKind& Kind = Pair.Value;
			const TSharedRef<FJsonObject> Node = MakeShared<FJsonObject>();
			Node->SetStringField(TEXT("module"), ModuleOf(Class));
			if (Class->HasAnyClassFlags(CLASS_Deprecated)) Node->SetBoolField(TEXT("deprecated"), true);
			Node->SetNumberField(TEXT("field_entries"), Kind.FieldEntries);
			if (Kind.Untemplated) Node->SetNumberField(TEXT("untemplated"), Kind.Untemplated);
			TArray<TSharedPtr<FJsonValue>> Variants;
			for (const TPair<FString, FVariant>& Variant : Kind.Variants)
			{
				const TSharedRef<FJsonObject> Shape = MakeShared<FJsonObject>();
				Shape->SetNumberField(TEXT("entries"), Variant.Value.Entries);
				TArray<TSharedPtr<FJsonValue>> Examples;
				for (const FString& Example : Variant.Value.Examples)
				{
					Examples.Add(MakeShared<FJsonValueString>(Example));
				}
				Shape->SetArrayField(TEXT("examples"), Examples);
				Shape->SetArrayField(TEXT("pins"), Variant.Value.Pins);
				Variants.Add(MakeShared<FJsonValueObject>(Shape));
			}
			Node->SetArrayField(TEXT("variants"), Variants);
			Out->SetObjectField(Class->GetPathName(), Node);
		}
		return Out;
	}

	/** Every property each native class and struct declares, with its flags. */
	TSharedRef<FJsonObject> Properties()
	{
		const TSharedRef<FJsonObject> Out = MakeShared<FJsonObject>();
		for (TObjectIterator<UStruct> It; It; ++It)
		{
			const UStruct* Struct = *It;
			const UClass* Class = Cast<UClass>(Struct);
			const UScriptStruct* ScriptStruct = Cast<UScriptStruct>(Struct);
			const bool bNative = Class ? Class->HasAnyClassFlags(CLASS_Native)
				: ScriptStruct && !Struct->IsA<UUserDefinedStruct>() && Struct->GetOutermost()->GetName().StartsWith(TEXT("/Script/"));
			if (!bNative)
			{
				continue;
			}
			const TSharedRef<FJsonObject> Type = MakeShared<FJsonObject>();
			Type->SetStringField(TEXT("module"), ModuleOf(Struct));
			Type->SetStringField(TEXT("kind"), Class ? TEXT("class") : TEXT("struct"));
			if (Class && Class->HasAnyClassFlags(CLASS_Deprecated)) Type->SetBoolField(TEXT("deprecated"), true);
			if (ScriptStruct && ScriptStruct->StructFlags & STRUCT_SerializeNative) Type->SetBoolField(TEXT("serialized_natively"), true);
			const TSharedRef<FJsonObject> Fields = MakeShared<FJsonObject>();
			for (TFieldIterator<FProperty> Field(Struct, EFieldIteratorFlags::ExcludeSuper); Field; ++Field)
			{
				const TSharedRef<FJsonObject> Property = MakeShared<FJsonObject>();
				Property->SetStringField(TEXT("type"), Field->GetCPPType());
				TArray<TSharedPtr<FJsonValue>> Flags;
				for (const TCHAR* Flag : ParsePropertyFlags(Field->PropertyFlags))
				{
					Flags.Add(MakeShared<FJsonValueString>(Flag));
				}
				Property->SetArrayField(TEXT("flags"), Flags);
				Fields->SetObjectField(Field->GetName(), Property);
			}
			Type->SetObjectField(TEXT("properties"), Fields);
			Out->SetObjectField(Struct->GetPathName(), Type);
		}
		return Out;
	}
}

int32 ULoomInventoryCommandlet::Main(const FString& Params)
{
	FString OutPath;
	if (!FParse::Value(*Params, TEXT("report="), OutPath))
	{
		UE_LOG(LogLoomInventory, Error, TEXT("LoomInventory: usage: -run=LoomInventory -report=<inventory.json>"));
		return 2;
	}
	const TSharedRef<FJsonObject> Report = MakeShared<FJsonObject>();
	FExtra Extra;
	Report->SetObjectField(TEXT("nodes"), Nodes(Extra));
	Report->SetObjectField(TEXT("macros"), Extra.Macros);
	Report->SetArrayField(TEXT("components"), Extra.Components);
	Report->SetObjectField(TEXT("types"), Properties());
	FString Text;
	FJsonSerializer::Serialize(Report, TJsonWriterFactory<TCHAR, TCondensedJsonPrintPolicy<TCHAR>>::Create(&Text));
	if (!FFileHelper::SaveStringToFile(Text, *OutPath, FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM))
	{
		UE_LOG(LogLoomInventory, Error, TEXT("LoomInventory: cannot write %s"), *OutPath);
		return 1;
	}
	UE_LOG(LogLoomInventory, Display, TEXT("LoomInventory: ok, %d node kinds, %d native types, report at %s"),
		Report->GetObjectField(TEXT("nodes"))->Values.Num(), Report->GetObjectField(TEXT("types"))->Values.Num(), *OutPath);
	return 0;
}
