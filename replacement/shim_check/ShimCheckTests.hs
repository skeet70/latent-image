{-# LANGUAGE OverloadedStrings #-}
module Main where

import Control.Monad (unless)
import Data.Aeson (eitherDecodeStrict', encode, object, (.=))
import Data.Bits ((.&.), (.|.), shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.Either (isRight)
import Data.Int (Int32)
import Data.List (isInfixOf, mapAccumL)
import qualified LinkedReferences as D
import qualified Data.Map.Strict as M
import Data.Word (Word32, Word8)
import qualified FujiAF.Host as H
import ShimCatalog
import StockEntries (hexWord)
import System.Directory (createDirectoryIfMissing, removeDirectoryRecursive)
import System.FilePath ((</>))
import System.IO.Error (tryIOError)

main :: IO ()
main = H.withTemporary "shim-check-behavior" $ \root -> do
  let bytes = fixture [("xm1_fixture",1)]
      digest = digestBytes bytes
      image = Image (ImageId "//fixture:image") (ContractPath "fixture.elf") [UnitId "fixture"] Production [] [SymbolName "xm1_fixture"] [] (Just digest) [] Nothing False
      evidence = Evidence (Just (imageId image)) Export [SymbolName "xm1_fixture"] [] [] Nothing "retained caller enters the linked fixture export" [] [] []
      pending = Predicates Unestablished Unestablished Unestablished
      row = Row (ShimId "fixture-entry") "fixture export" StockExport "retained caller" Owned "all callers use the direct owned entry" Required [evidence] pending Nothing []
      unit = Unit (UnitId "fixture") "Synthetic behavioral fixture, not firmware evidence." LinkedUnit [row]
      manifest = Manifest [image] []
      run owners images = checkAll root owners images
      expect code action = action >>= \result -> unless (refusalCode result == Just code) (H.failH ("expected " ++ show code ++ ", got " ++ show result))
      withRow replacement = [unit {unitRows = [replacement]}]
      fixtureDirectory = root </> "replacement/fixture"
  createDirectoryIfMissing True fixtureDirectory
  writeEntries root [] [] []
  writeFile (fixtureDirectory </> "BUILD.bazel") "xm1_rust_elf(name = \"image\", asm_srcs = [\"entry.S\"])\n"
  writeFile (fixtureDirectory </> "entry.S") ""
  B.writeFile (root </> "fixture.elf") bytes
  accepted <- run [unit] manifest
  unless (rowsOf accepted == Right [(imageId image,digest,[RowOutcome (rowId row) Unestablished Required])]) (H.failH "owned other side must remain pending without comparison and caller closure")
  expect MissingDeclaration (run [] manifest)
  expect MissingDeclaration (run [unit {unitRows = []}] manifest)
  expect MissingExport (run (withRow row {rowEvidence = [evidence {evidenceSymbols = [SymbolName "xm1_absent"]}]}) manifest)
  expect StaleArtifact (run [unit] (Manifest [image {imageExpected = Just (Digest (replicate 64 '0'))}] []))
  expect StaleArtifact (run [unit] (Manifest [image {imageExpected = Nothing}] []))
  expect FalseRemoval (run (withRow row {rowState = Removed}) manifest)
  expect FalseRemoval (run (withRow row {rowState = ConditionMet}) manifest)
  expect FalseRemoval (run (withRow row {rowState = Removed,rowPredicates = Predicates Established Established Established}) manifest)
  expect ContradictorySeam (run (withRow row {rowEvidence = [evidence {evidenceImage = Just (ImageId "//fixture:other")}]}) (Manifest [image,image {imageId = ImageId "//fixture:other",imageElf = ContractPath "other.elf",imageUnits = []}] []))
  expect UnboundSeam (run (withRow row {rowEvidence = [evidence {evidenceKind = Layout,evidenceSymbols = [],evidenceContract = Just (ContractPath "fixture.ld")}]}) manifest)
  let importedBytes = fixture [("xm1_fixture",1),("retained_service",0)]
      imported = image {imageExpected = Just (digestBytes importedBytes)}
  B.writeFile (root </> "fixture.elf") importedBytes
  expect UnexpectedImport (run [unit] (Manifest [imported] []))
  let absoluteBytes = fixture [("xm1_fixture",1),("retained_service",0xfff1)]
      absolute = image {imageExpected = Just (digestBytes absoluteBytes)}
  B.writeFile (root </> "fixture.elf") absoluteBytes
  expect UnexpectedImport (run [unit] (Manifest [absolute] []))
  let localBytes = fixtureWithBindings [("xm1_fixture",1,0x12),("rb_private",1,0x02)]
  B.writeFile (root </> "fixture.elf") localBytes
  localResult <- run [unit] (Manifest [image {imageExpected = Just (digestBytes localBytes)}] [])
  unless (isRight localResult) (H.failH "a private local function is not an exported shim")
  let unprefixedBytes = fixture [("xm1_fixture",1),("stock_facade",1)]
  B.writeFile (root </> "fixture.elf") unprefixedBytes
  expect MissingDeclaration (run [unit] (Manifest [image {imageExpected = Just (digestBytes unprefixedBytes)}] []))
  let privateImportBytes = fixture [("xm1_fixture",1),("__retained_service",0xfff1)]
  B.writeFile (root </> "fixture.elf") privateImportBytes
  expect UnexpectedImport (run [unit] (Manifest [image {imageExpected = Just (digestBytes privateImportBytes)}] []))
  B.writeFile (root </> "fixture.elf") bytes
  writeFile (root </> "fixture.ld") "Synthetic fixture layout contract.\n"
  let layout = evidence {evidenceKind = Layout,evidenceSymbols = [],evidenceAddresses = [GuestAddress 0x1000],evidenceContract = Just (ContractPath "fixture.ld")}
  layoutResult <- run (withRow row {rowEvidence = [evidence,layout]}) manifest
  unless (isRight layoutResult) (H.failH "linked layout anchor should be admitted")
  expect UnboundSeam (run (withRow row {rowEvidence = [evidence,layout {evidenceAddresses = [GuestAddress 0x2000]}]}) manifest)
  expect UnboundSeam (run (withRow row {rowEvidence = [evidence,layout {evidenceAddresses = [],evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = [GuestAddress 0x65722c]}]}) manifest)
  let directBytes = fixtureWithInstructions [0xeb0007fe] [("xm1_fixture",1,0x12)]
  B.writeFile (root </> "fixture.elf") directBytes
  expect UnexpectedImport (run [unit] (Manifest [image {imageExpected = Just (digestBytes directBytes)}] []))
  let computedBytes = fixtureWithInstructions [0xe59f5010,0xe12fff35,0xe2857f69,0xe12fff37,0xe12fff1e,0xe1a00000,0x2000] [("xm1_fixture",1,0x12)]
      computedImage = image {imageExpected = Just (digestBytes computedBytes)}
      retained = evidence {evidenceKind = RetainedEntry,evidenceTargets = [GuestAddress 0x2000,GuestAddress 0x21a4],evidenceContract = Just (ContractPath "fixture.ld")}
  B.writeFile (root </> "fixture.elf") computedBytes
  computedResult <- run (withRow row {rowEvidence = [evidence,retained]}) (Manifest [computedImage] [])
  unless (isRight computedResult) (H.failH "constant retained calls preserve callee-saved address provenance")
  expect UnexpectedImport (run (withRow row {rowEvidence = [evidence,retained {evidenceTargets = [GuestAddress 0x2000]}]}) (Manifest [computedImage] []))
  let joinedBytes = fixtureWithInstructions [0xe3500000,0x0a000001,0xe59f3010,0xea000000,0xe59f300c,0xe12fff33,0xe12fff1e,0xe1a00000,0x2000,0x3000] [("xm1_fixture",1,0x12)]
  B.writeFile (root </> "fixture.elf") joinedBytes
  joinedResult <- run (withRow row {rowEvidence = [evidence,retained {evidenceTargets = [GuestAddress 0x2000,GuestAddress 0x3000]}]}) (Manifest [image {imageExpected = Just (digestBytes joinedBytes)}] [])
  unless (isRight joinedResult) (H.failH "each constant reaching a joined call yields its target")
  let scalarBytes = fixtureWithInstructions [0xe12fff1e,0x3000] [("xm1_fixture",1,0x12)]
  B.writeFile (root </> "fixture.elf") scalarBytes
  expect UnboundSeam (run (withRow row {rowEvidence = [evidence,retained {evidenceTargets = [GuestAddress 0x3000]}]}) (Manifest [image {imageExpected = Just (digestBytes scalarBytes)}] []))
  B.writeFile (root </> "fixture.elf") bytes
  expect StaleArtifact (run [unit] (Manifest [image {imageQualified = [PinnedArtifact (ContractPath "fixture.ld") (Digest (replicate 64 '0'))]}] []))
  let falseRow = row {rowPredicates = Predicates Refuted Unestablished Established}
  falseResult <- run (withRow falseRow) manifest
  unless (rowsOf falseResult == Right [(imageId image,digest,[RowOutcome (rowId row) Refuted Required])]) (H.failH "false differs from unestablished")
  let Digest imageHash = digest
      proofBytes = L.toStrict (encode (object ["schema" .= (1 :: Int),"image" .= ("//fixture:image" :: String),"image_sha256" .= imageHash,"compared_units" .= (["fixture","fixture-caller"] :: [String]),"predicates" .= object ["caller_closure" .= ("true" :: String),"same_image_comparison" .= ("true" :: String),"direct_owned_api" .= ("true" :: String)],"accepted" .= True]))
      comparison = ComparisonReceipt (ContractPath "comparison.json") (digestBytes proofBytes) digest
      removedRow = row {rowId = ShimId "retired-entry",rowState = Removed,rowPredicates = Predicates Established Established Established,rowComparison = Just comparison,rowEvidence = [evidence {evidenceSymbols = [SymbolName "xm1_retired"]}]}
      caller = Unit (UnitId "fixture-caller") "Synthetic same-image caller." ModuleUnit []
      joined = image {imageUnits = [unitId unit,unitId caller]}
  B.writeFile (root </> "comparison.json") proofBytes
  removedResult <- run [unit {unitRows = [row,removedRow]},caller] (Manifest [joined] [])
  unless (rowsOf removedResult == Right [(imageId image,digest,[RowOutcome (rowId row) Unestablished Required,RowOutcome (rowId removedRow) Established Removed])]) (H.failH "qualified same-image removal with absent seam should pass")
  let missingConsumer = Unit (UnitId "fixture-third-consumer") "Declared consumer outside this image." ModuleUnit []
  expect FalseRemoval (run [unit {unitRows = [row,removedRow {rowConsumers = [unitId missingConsumer]}]},caller,missingConsumer] (Manifest [joined] []))
  expect FalseRemoval (run [unit {unitRows = [row,removedRow {rowEvidence = [evidence]}]},caller] (Manifest [joined] []))
  B.writeFile (root </> "comparison.json") "{}"
  expect StaleArtifact (run [unit {unitRows = [row,removedRow]},caller] (Manifest [joined] []))
  let nonlinked = row {rowEvidence = [Evidence Nothing Reference [] [] [] (Just (ContractPath "fixture.ld")) "no linked production artifact exists" [] [] []]}
      referenceUnit = unit {unitClass = ReferenceUnit,unitRows = [nonlinked]}
  referenceResult <- run [referenceUnit] (Manifest [] [ReferenceArtifact (ImageId "//fixture:reference") [UnitId "fixture"] (ContractPath "fixture.ld") "frozen reference-only fixture"])
  unless (referenceResult == Right []) (H.failH "nonlinked reference cannot masquerade as a checked image")
  unless (either (const True) (const False) (eitherDecodeStrict' "\"maybe\"" :: Either String Truth)) (H.failH "unknown predicate must be rejected at boundary")
  let regression :: String -> ErrorCode -> B.ByteString -> [Unit] -> Image -> IO (String,ErrorCode,Maybe ErrorCode)
      regression label expected fixtureBytes owners candidate = do
        B.writeFile (root </> "fixture.elf") fixtureBytes
        observed <- run owners (Manifest [candidate {imageExpected = Just (digestBytes fixtureBytes)}] [])
        pure (label,expected,refusalCode observed)
      conditionalBytes = fixtureWithInstructions [0x059ff000,0xe12fff1e,0x2000] [("xm1_fixture",1,0x12)]
      barrierBytes = fixtureWithInstructions [0xe59f3008,0xf57ff04f,0xe12fff33,0xe12fff1e,0x2000] [("xm1_fixture",1,0x12)]
      statusBytes = fixtureWithInstructions [0xe59f3008,0xe121f000,0xe12fff33,0xe12fff1e,0x2000] [("xm1_fixture",1,0x12)]
      exclusiveBytes = fixtureWithInstructions [0xe59f3008,0xe1901f9f,0xe12fff33,0xe12fff1e,0x2000] [("xm1_fixture",1,0x12)]
      untypedBytes = fixtureWithBindings [("xm1_fixture",1,0x10)]
      privateExportBytes = fixtureWithBindings [("xm1_fixture",1,0x02)]
      absoluteExportBytes = fixtureWithBindings [("xm1_fixture",0xfff1,0x12)]
      foreignProof = L.toStrict (encode (object ["schema" .= (1 :: Int),"image" .= ("//fixture:image" :: String),"image_sha256" .= imageHash,"compared_units" .= (["fixture","not-linked"] :: [String]),"predicates" .= object ["caller_closure" .= ("true" :: String),"same_image_comparison" .= ("true" :: String),"direct_owned_api" .= ("true" :: String)],"accepted" .= True]))
      foreignComparison = ComparisonReceipt (ContractPath "foreign-comparison.json") (digestBytes foreignProof) digest
  B.writeFile (root </> "foreign-comparison.json") foreignProof
  regressions <- sequence
    [ regression "conditional constant PC transfer" UnexpectedImport conditionalBytes [unit] image
    , regression "call through a register after a barrier" UnexpectedImport barrierBytes [unit] image
    , regression "call through a register after MSR" UnexpectedImport statusBytes [unit] image
    , regression "call through a register after LDREX of another register" UnexpectedImport exclusiveBytes [unit] image
    , regression "allowlisted import without family" MissingDeclaration absoluteBytes [unit] image {imageImports = [SymbolName "retained_service"]}
    , regression "comparison participant outside image" FalseRemoval bytes [unit {unitRows = [row,removedRow {rowComparison = Just foreignComparison}]}] image
    , regression "untyped global without family" MissingDeclaration untypedBytes [unit {unitRows = []}] image
    , regression "required export is local" MissingExport privateExportBytes [unit] image
    , regression "family export is local" MissingExport privateExportBytes [unit] image {imageExports = []}
    , regression "required export is absolute" MissingExport absoluteExportBytes [unit] image {imageImports = [SymbolName "xm1_fixture"]}
    , regression "family export is absolute" MissingExport absoluteExportBytes [unit] image {imageExports = [],imageImports = [SymbolName "xm1_fixture"]}
    , regression "linked symbol claimed reference-only" ContradictorySeam bytes [unit {unitRows = [row,nonlinked {rowId = ShimId "false-reference",rowEvidence = [Evidence Nothing Reference [SymbolName "xm1_fixture"] [] [] (Just (ContractPath "fixture.ld")) "this entry is claimed absent" [] [] []]}]}] image
    ]
  B.writeFile (root </> "fixture.elf") untypedBytes
  declaredUntyped <- run [unit] (Manifest [image {imageExpected = Just (digestBytes untypedBytes)}] [])
  unless (isRight declaredUntyped) (H.failH "declared global untyped entry should remain admitted")
  B.writeFile (root </> "fixture.elf") absoluteBytes
  declaredImport <- run (withRow row {rowEvidence = [evidence,evidence {evidenceKind = Import,evidenceSymbols = [SymbolName "retained_service"]}]}) (Manifest [image {imageImports = [SymbolName "retained_service"],imageExpected = Just (digestBytes absoluteBytes)}] [])
  unless (isRight declaredImport) (H.failH "allowlisted import with its family should remain admitted")
  -- A constant branch to a global label one past .text (0x100c) is not allocated; only this image's own publication
  -- row may declare it.
  let endpointBytes = fixtureWithValues [0xe59f1000,0xe12fff11,0x100c] [("xm1_fixture",1,0x12,0x1000),("__fixture_end",1,0x10,0x100c)]
      endpointImage = image {imageExpected = Just (digestBytes endpointBytes)}
      endpointLabel = evidence {evidenceKind = Publication,evidenceSymbols = [SymbolName "__fixture_end"],evidenceContract = Just (ContractPath "fixture.ld")}
  B.writeFile (root </> "fixture.elf") endpointBytes
  expect UnexpectedImport (run (withRow row {rowEvidence = [evidence,endpointLabel {evidenceKind = Layout}]}) (Manifest [endpointImage] []))
  endpointResult <- run (withRow row {rowEvidence = [evidence,endpointLabel]}) (Manifest [endpointImage] [])
  unless (isRight endpointResult) (H.failH "a published endpoint label of this image should bound its own reference")
  -- 0x0a0b6253, a word of xm1_property_service's PROPERTIES table in the engine image, decodes as `beq 0x2d9958` at
  -- 0x1004. Inside a data object of an executable section it is data; outside one it stays a branch site.
  let tableWords = [0xe12fff1e,0x0a0b6253]
      objectBytes = fixtureWithSymbols tableWords [("xm1_fixture",1,0x12,0x1000,4),("fixture_table",1,0x01,0x1004,4)]
      looseBytes = fixtureWithSymbols tableWords [("xm1_fixture",1,0x12,0x1000,4)]
  B.writeFile (root </> "fixture.elf") objectBytes
  objectResult <- run [unit] (Manifest [image {imageExpected = Just (digestBytes objectBytes)}] [])
  unless (isRight objectResult) (H.failH "a data object's word in an executable section is not a branch site")
  B.writeFile (root </> "fixture.elf") looseBytes
  expect UnexpectedImport (run [unit] (Manifest [image {imageExpected = Just (digestBytes looseBytes)}] []))
  let undeclaredDirectory = root </> "replacement/undeclared"
      rootDirectory = root </> "replacement/rtos_platform"
  createDirectoryIfMissing True undeclaredDirectory
  writeFile (undeclaredDirectory </> "BUILD.bazel") "xm1_rust_elf(name = \"new-image\", asm_srcs = [\"entry.S\"])\n"
  writeFile (undeclaredDirectory </> "entry.S") ""
  undeclared <- regression "new firmware unit without declaration" MissingDeclaration bytes [unit] image
  removeDirectoryRecursive undeclaredDirectory
  createDirectoryIfMissing True rootDirectory
  writeFile (rootDirectory </> "BUILD.bazel") "_STAGE_LINKED_INPUTS = [\"//fixture:image.bin\", \"//fixture:image.symbols\"]\nhaskell_binary(name = \"stage-platform\", data = _STAGE_LINKED_INPUTS)\n"
  baselineComposition <- run [unit] manifest
  unless (isRight baselineComposition) (H.failH "declared platform stage input should remain admitted")
  writeFile (rootDirectory </> "BUILD.bazel") "_STAGE_LINKED_INPUTS = [\"//fixture:image.bin\", \"//fixture:image.symbols\", \"//fixture:new.bin\", \"//fixture:new.symbols\"]\nhaskell_binary(name = \"stage-platform\", data = _STAGE_LINKED_INPUTS)\n"
  missingConstituent <- regression "new platform stage input without image binding" MissingDeclaration bytes [unit] image
  writeFile (rootDirectory </> "BUILD.bazel") "_STARTUP_INPUTS = [\"//fixture:image.bin\"]\n_PLATFORM_INPUTS = [\"//fixture:new.bin\"]\n_STAGE_LINKED_INPUTS = _STARTUP_INPUTS + _PLATFORM_INPUTS\nhaskell_binary(name = \"stage-platform\", data = _STAGE_LINKED_INPUTS)\n"
  aliasedConstituent <- regression "Stage alias concatenation hides platform constituent" MissingDeclaration bytes [unit] image
  writeFile (rootDirectory </> "BUILD.bazel") "_STARTUP_INPUTS = [\"//fixture:image.bin\", \"//fixture:new.bin\"]\n_PLATFORM_INPUTS = []\n_STAGE_LINKED_INPUTS = _STARTUP_INPUTS + _PLATFORM_INPUTS\nhaskell_binary(name = \"stage-platform\", data = _STAGE_LINKED_INPUTS)\n"
  aliasedStartup <- regression "Stage alias concatenation hides startup constituent" MissingDeclaration bytes [unit] image
  writeFile (rootDirectory </> "BUILD.bazel") "haskell_binary(name = \"stage-platform\", data = [\"//fixture:image.bin\"])\n"
  createDirectoryIfMissing True undeclaredDirectory
  writeFile (undeclaredDirectory </> "entry.rs") ""
  writeFile (undeclaredDirectory </> "BUILD.bazel") "genrule(name = \"firmware\", srcs = [\"entry.rs\"], outs = [\"firmware.o\"], cmd = \"output=$$(nix-build --no-out-link firmware.nix); $(location @lab_lld//:bin/ld.lld) -m armelf -r $$output/lib/firmware.a -o $@\", tools = [\"@lab_lld//:bin/ld.lld\"])\n"
  nativeNixUnit <- regression "Nix ARM-link producer without declaration" MissingDeclaration bytes [unit] image
  removeDirectoryRecursive undeclaredDirectory
  let failures = [(label,expected,observed) | (label,expected,observed) <- regressions ++ [undeclared,missingConstituent,aliasedConstituent,aliasedStartup,nativeNixUnit], observed /= Just expected]
  mapM_ print failures
  unless (null failures) (H.failH "linked admission regressions failed")
  writeFile (rootDirectory </> "BUILD.bazel") "_STARTUP_INPUTS = [\"//fixture:image.bin\"]\n_PLATFORM_INPUTS = []\n_ALIAS = (_STARTUP_INPUTS + _PLATFORM_INPUTS)\n_STAGE_LINKED_INPUTS = _ALIAS\nhaskell_binary(name = \"stage-platform\", data = _STAGE_LINKED_INPUTS)\n"
  aliasedBaseline <- run [unit] manifest
  unless (aliasedBaseline == accepted) (H.failH "alias and concatenation refactoring changes admitted composition")
  mapM_ (\declarations -> do
    writeFile (rootDirectory </> "BUILD.bazel") (declarations ++ "\nhaskell_binary(name = \"stage-platform\", data = _STAGE_LINKED_INPUTS)\n")
    attempt <- tryIOError (run [unit] manifest)
    unless (either (const True) (either (const True) (const False)) attempt) (H.failH "unresolved or unsupported composition metadata was admitted"))
    [ "_STAGE_LINKED_INPUTS = _MISSING"
    , "_STAGE_LINKED_INPUTS = _ALIAS\n_ALIAS = _STAGE_LINKED_INPUTS"
    , "_STARTUP_INPUTS = [\"//fixture:image.bin\"]\n_STAGE_LINKED_INPUTS = _STARTUP_INPUTS[0:]"
    , "_STAGE_LINKED_INPUTS = []"
    , "_STAGE_LINKED_INPUTS = [\"//fixture:image.bin\"]\n_STAGE_LINKED_INPUTS += [\"//fixture:new.bin\"]"
    , "_STAGE_LINKED_INPUTS = [\"//fixture:image.bin\"]\n_STAGE_LINKED_INPUTS.append(\"//fixture:new.bin\")"
    , "_STAGE_LINKED_INPUTS = [\"//fixture:image.bin\"]\n_STAGE_LINKED_INPUTS = [\"//fixture:new.bin\"]"
    ]
  mutationOutcomes <- mapM (\(label,declarations) -> do
    writeFile (rootDirectory </> "BUILD.bazel") (declarations ++ "\nhaskell_binary(name = \"stage-platform\", data = _STAGE_LINKED_INPUTS)\n")
    attempt <- tryIOError (run [unit] manifest)
    pure (label,either (const True) (either (const True) (const False)) attempt))
    [ ("mutation through reverse alias" :: String,"_STAGE_LINKED_INPUTS = [\"//fixture:image.bin\"]\n_ALIAS = _STAGE_LINKED_INPUTS\n_ALIAS.append(\"//fixture:new.bin\")")
    , ("indexed constituent replacement","_STAGE_LINKED_INPUTS = [\"//fixture:image.bin\"]\n_STAGE_LINKED_INPUTS[0] = \"//fixture:new.bin\"")
    , ("mutation assigned to unrelated binding","_STAGE_LINKED_INPUTS = [\"//fixture:image.bin\"]\n_ALIAS = _STAGE_LINKED_INPUTS\n_UNUSED = _ALIAS.append(\"//fixture:new.bin\")")
    , ("augmentation through reverse alias","_STAGE_LINKED_INPUTS = [\"//fixture:image.bin\"]\n_ALIAS = _STAGE_LINKED_INPUTS\n_ALIAS += [\"//fixture:new.bin\"]")
    ]
  let admittedMutations = filter (not . snd) mutationOutcomes
  mapM_ print admittedMutations
  unless (null admittedMutations) (H.failH "mutable platform stage metadata was admitted")
  writeFile (rootDirectory </> "BUILD.bazel") "haskell_binary(name = \"stage-platform\", data = [\"//fixture:image.bin\"])\n"
  -- Dispatchers. `_RNvCs0_7fixture8dispatch` at 0x1000 is `bx r0`: a local function transferring to its
  -- entry r0. A constant-target call carries an exactly derived stock constant the rows declare.
  let dispatchSymbol = "_RNvCs0_7fixture8dispatch"
      forwarder = "_RNvCs0_7fixture7forward"
      local name at size = (name,1,0x02,at,size)
      exported at size = ("xm1_fixture",1,0x12,at,size)
      dispatching instructions symbols declarations targets = do
        let elfBytes = fixtureWithSymbols instructions symbols
        B.writeFile (root </> "fixture.elf") elfBytes
        run (withRow row {rowEvidence = [evidence,retained {evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = map GuestAddress targets,evidenceDispatchers = declarations}]}) (Manifest [image {imageExpected = Just (digestBytes elfBytes)}] [])
      expectDispatch code detail action = action >>= \result -> case result of
        Left (Refusal observed text) | observed == code && detail `isInfixOf` text -> pure ()
        _ -> H.failH ("expected " ++ show code ++ " naming " ++ detail ++ ", got " ++ show result)
      -- push {r4, lr}; LOAD; bl 0x1000; pop {r4, pc}; nop; LITERAL, after the dispatcher.
      constantCall load literal = [0xe12fff10,0xe92d4010,load,branch True 0x100c 0x1000,0xe8bd8010,0xe1a00000,literal]
      constantSymbols = [local dispatchSymbol 0x1000 4,exported 0x1004 0x18]
      constantTarget = [D.Dispatcher dispatchSymbol 0 D.ConstantTarget Nothing]
      literalLoad = 0xe59f0008
  admittedConstant <- dispatching (constantCall literalLoad 0x2000) constantSymbols constantTarget [0x2000]
  unless (isRight admittedConstant) (H.failH ("a declared stock constant through a declared dispatcher should be admitted: " ++ show admittedConstant))
  expect UnboundSeam (dispatching (constantCall literalLoad 0x2000) constantSymbols [] [0x2000])
  expectDispatch UnexpectedImport "12288" (dispatching (constantCall literalLoad 0x3000) constantSymbols constantTarget [])
  expectDispatch UnexpectedImport "constant-target dispatcher" (dispatching (constantCall literalLoad 0x1004) constantSymbols constantTarget [])
  expectDispatch UnboundSeam "refused-call:0x0000100c" (dispatching (constantCall 0xe59d0000 0x2000) constantSymbols constantTarget [0x2000])
  -- A value is exact when it comes from exact operands through an operation the walk models completely:
  -- ldr r0, =0x2000; add r0, r0, #4 carries 0x2004.
  let arithmetic step = [0xe12fff10,0xe92d4010,literalLoad,step,branch True 0x1010 0x1000,0xe8bd8010,0x2000]
  baseOffset <- dispatching (arithmetic 0xe2800004) constantSymbols constantTarget [0x2004]
  unless (isRight baseOffset) (H.failH ("a base plus an immediate is an exact target: " ++ show baseOffset))
  -- add r0, r0, r1, lsl #2: an operation the walk does not model.
  expectDispatch UnboundSeam "refused-call:0x00001010:xm1_fixture->_RNvCs0_7fixture8dispatch:unknown" (dispatching (arithmetic 0xe0800101) constantSymbols constantTarget [0x2000])
  -- cmp r1, #0; beq; ldr r0, =0x2000 | ldr r0, =0x3000; bl: two paths bring two exact constants, an exact set whose
  -- every member is a target the rows must declare.
  let twoPaths = [0xe12fff10,0xe92d4010,0xe3510000,0x0a000001,0xe59f0010,0xea000000,0xe59f000c,branch True 0x101c 0x1000,0xe8bd8010,0xe1a00000,0x2000,0x3000]
      twoPathSymbols = [local dispatchSymbol 0x1000 4,exported 0x1004 0x2c]
  joinedSet <- dispatching twoPaths twoPathSymbols constantTarget [0x2000,0x3000]
  unless (isRight joinedSet) (H.failH ("a join of exact constants is an exact set: " ++ show joinedSet))
  expectDispatch UnexpectedImport "12288" (dispatching twoPaths twoPathSymbols constantTarget [0x2000])
  -- An owned-target call carries an address in this image's code.
  ownedTarget <- dispatching (constantCall literalLoad 0x1004) constantSymbols [D.Dispatcher dispatchSymbol 0 D.OwnedTarget Nothing] []
  unless (isRight ownedTarget) (H.failH ("an owned target inside the image should be admitted: " ++ show ownedTarget))
  expectDispatch UnboundSeam "outside-image-code:0x00002000" (dispatching (constantCall literalLoad 0x2000) constantSymbols [D.Dispatcher dispatchSymbol 0 D.OwnedTarget Nothing] [0x2000])
  -- The forwarder at 0x1004 passes its own entry r0 on (after a nop, or after adding 4 to it); its caller
  -- at 0x1014 loads the stock constant.
  let forwarding step = [0xe12fff10,0xe92d4010,step,branch True 0x100c 0x1000,0xe8bd8010,0xe92d4010,0xe59f0008,branch True 0x101c 0x1004,0xe8bd8010,0xe1a00000,0x2000]
      forwardingSymbols = [local dispatchSymbol 0x1000 4,local forwarder 0x1004 0x10,exported 0x1014 0x18]
      forwardingTargets = [D.Dispatcher dispatchSymbol 0 D.ConstantTarget Nothing,D.Dispatcher forwarder 0 D.ConstantTarget Nothing]
  forwarded <- dispatching (forwarding 0xe1a00000) forwardingSymbols forwardingTargets [0x2000]
  unless (isRight forwarded) (H.failH ("an unmodified forwarded target should be admitted: " ++ show forwarded))
  expect UnboundSeam (dispatching (forwarding 0xe1a00000) forwardingSymbols constantTarget [0x2000])
  expectDispatch UnboundSeam "refused-call:0x0000100c" (dispatching (forwarding 0xe2800004) forwardingSymbols forwardingTargets [0x2000])
  -- A stock-callback target: the exported caller loads it from its r0 structure at +4 ([str r2, [r0, #4];]
  -- ldr r0, [r0, #4]; b 0x1000).
  let callback stores = [0xe12fff10] ++ stores ++ [0xe5900004,branch False (0x1008 + 4 * fromIntegral (length stores)) 0x1000]
      callbackSymbols stores = [local dispatchSymbol 0x1000 4,exported 0x1004 (8 + 4 * fromIntegral (length stores))]
      fromField path = [D.Dispatcher dispatchSymbol 0 (D.CallbackTarget [D.FieldOf "xm1_fixture" 0 path]) Nothing]
      store = [0xe5802004 :: Word32]
  fromDeclaredField <- dispatching (callback []) (callbackSymbols []) (fromField [4]) []
  unless (isRight fromDeclaredField) (H.failH ("a callback loaded from its declared field should be admitted: " ++ show fromDeclaredField))
  expectDispatch UnboundSeam "refused-call:0x00001008" (dispatching (callback []) (callbackSymbols []) (fromField [8]) [])
  expectDispatch UnboundSeam "refused-call:0x0000100c" (dispatching (callback store) (callbackSymbols store) (fromField [4]) [])
  -- A site exception takes a call the rules refuse while the site holds its declared word.
  let excepting word = do
        let elfBytes = fixtureWithSymbols (constantCall 0xe59d0000 0x2000) constantSymbols
        B.writeFile (root </> "fixture.elf") elfBytes
        run (withRow row {rowEvidence = [evidence,retained {evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = [],evidenceDispatchers = constantTarget,evidenceSiteExceptions = [D.SiteException 0x100c word "a word read from the stack" [] [] []]}]}) (Manifest [image {imageExpected = Just (digestBytes elfBytes)}] [])
  excepted <- excepting (branch True 0x100c 0x1000)
  unless (isRight excepted) (H.failH ("a declared site exception bound to its word should be admitted: " ++ show excepted))
  expectDispatch UnboundSeam "refused-call:0x0000100c" (excepting 0xe1a00000)
  -- A stock-table callback: the exported caller loads its target from the stock table 0x5000 at the index in r2
  -- (ldr r1, =0x5000; ldr r0, [r1, r2, lsl #2]; b 0x1000).
  let indexedCall = [0xe12fff10,0xe59f1008,0xe7910102,branch False 0x100c 0x1000,0xe1a00000,0x5000]
      stockTable tables = [D.Dispatcher dispatchSymbol 0 (D.CallbackTarget [D.StockTable table 1 | table <- tables]) Nothing]
      indexedSymbols = [local dispatchSymbol 0x1000 4,exported 0x1004 0x14]
  fromTable <- dispatching indexedCall indexedSymbols (stockTable [0x5000]) []
  unless (isRight fromTable) (H.failH ("a callback loaded from its declared stock table should be admitted: " ++ show fromTable))
  expectDispatch UnboundSeam "refused-call:0x0000100c" (dispatching indexedCall indexedSymbols (stockTable [0x6000]) [])
  expectDispatch UnboundSeam "image-table-provenance:0x00001000" (dispatching indexedCall indexedSymbols (stockTable [0x1000,0x5000]) [])
  -- An owned-target call through an in-image table: the local taker at 0x1004 loads its target from word 1 of the
  -- table its caller passes in r1 (ldr r1, =0x3000 at the only call), here the read-only word 0x3004.
  let tableBytes entry = fixtureWithData [0xe12fff10,0xe5910004,branch False 0x1008 0x1000,0xe92d4010,0xe59f1004,branch True 0x1014 0x1004,0xe8bd8010,0x3000] [0,entry]
        [local dispatchSymbol 0x1000 4,local "_RNvCs0_7fixture5taker" 0x1004 8,exported 0x100c 0x14]
      throughTable entry = do
        let elfBytes = tableBytes entry
        B.writeFile (root </> "fixture.elf") elfBytes
        run (withRow row {rowEvidence = [evidence,retained {evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = [],evidenceDispatchers = [D.Dispatcher dispatchSymbol 0 D.OwnedTarget Nothing]}]}) (Manifest [image {imageExpected = Just (digestBytes elfBytes)}] [])
  ownedTable <- throughTable 0x100c
  unless (isRight ownedTable) (H.failH ("an owned target loaded from an in-image table should be admitted: " ++ show ownedTable))
  expectDispatch UnboundSeam "table-outside-image:0x00003004" (throughTable 0x2000)
  -- The range rule: stock code in [0x2000, 0x4000) holds one verified entry, 0x2000, and the words at 0x3000-0x3004.
  writeEntries root [(0x2000,0x4000)] [(0x2000,4)] [(0x3000,0xe92d4010),(0x3004,0xe1a00000)]
  let rangedOn enforced literal targets exceptions = do
        let elfBytes = fixtureWithSymbols (constantCall literalLoad literal) constantSymbols
        B.writeFile (root </> "fixture.elf") elfBytes
        run (withRow row {rowEvidence = [evidence,retained {evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = map GuestAddress targets,evidenceDispatchers = constantTarget,evidenceCodeExceptions = exceptions}]}) (Manifest [image {imageExpected = Just (digestBytes elfBytes),imageRangeEnforced = enforced}] [])
      ranged = rangedOn True
  verified <- ranged 0x2000 [0x2000] []
  unless (isRight verified) (H.failH ("a verified stock entry should be admitted: " ++ show verified))
  expectDispatch UnverifiedStockEntry "0x00003000" (ranged 0x3000 [0x3000] [])
  -- Not enforced, the rule reports what it finds and admits the image.
  reported <- rangedOn False 0x3000 [0x3000] []
  unless (fmap (map outcomeRangeUnverified) reported == Right [[0x3000]]) (H.failH ("an image the rule is not enforced on is reported, not refused: " ++ show reported))
  -- A transfer outside the stock code ranges and every image of the manifest is refused, not passed.
  expectDispatch UnverifiedStockEntry "0x00005000" (ranged 0x5000 [0x5000] [])
  asData <- ranged 0x3000 [] [CodeAsData 0x3000]
  unless (isRight asData) (H.failH ("a code word read as data with its stock word should be admitted: " ++ show asData))
  expect UnverifiedStockEntry (ranged 0x3008 [] [CodeAsData 0x3008])
  continuation <- ranged 0x3004 [] [GuardContinuation 0x3004 0x3000]
  unless (isRight continuation) (H.failH ("the word after a guard's site should be admitted: " ++ show continuation))
  expect UnverifiedStockEntry (ranged 0x3004 [] [GuardContinuation 0x3004 0x2ffc])
  patched <- ranged 0x3000 [] [PatchSite 0x3000 0xe92d4010]
  unless (isRight patched) (H.failH ("a patch site with its stock word should be admitted: " ++ show patched))
  expect UnverifiedStockEntry (ranged 0x3000 [] [PatchSite 0x3000 0xe1a00000])
  -- Argument words: 0x2000 reads six; a call passing fewer is refused, one passing six admitted, and a dispatcher
  -- with no count is reported by name with its resolved call.
  writeEntries root [(0x2000,0x4000)] [(0x2000,6)] []
  let counted count = [D.Dispatcher dispatchSymbol 0 D.ConstantTarget count]
  expectDispatch UnverifiedStockEntry "argument words" (dispatching (constantCall literalLoad 0x2000) constantSymbols (counted (Just (D.FixedWords 2))) [0x2000])
  enough <- dispatching (constantCall literalLoad 0x2000) constantSymbols (counted (Just (D.FixedWords 6))) [0x2000]
  unless (isRight enough) (H.failH ("a call passing the words its stock target reads should be admitted: " ++ show enough))
  untraced <- dispatching (constantCall literalLoad 0x2000) constantSymbols (counted Nothing) [0x2000]
  unless (fmap (map outcomeUntraced) untraced == Right [[dispatchSymbol,"0x0000100c:" ++ dispatchSymbol]]) (H.failH ("an untraced word count is reported by name: " ++ show untraced))
  -- The variant line: the variant calls 0x3000 where its base calls 0x2000.
  let baseBytes = fixtureWithSymbols (constantCall literalLoad 0x2000) constantSymbols
      variantBytes = fixtureWithSymbols (constantCall literalLoad 0x3000) constantSymbols
      variantImage = image {imageId = ImageId "//fixture:variant",imageElf = ContractPath "variant.elf",imageExpected = Just (digestBytes variantBytes),imageVariantOf = Just (imageId image)}
      calling at target = retained {evidenceImage = Just at,evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = [GuestAddress target],evidenceDispatchers = constantTarget}
  B.writeFile (root </> "fixture.elf") baseBytes
  B.writeFile (root </> "variant.elf") variantBytes
  variants <- run (withRow row {rowEvidence = [evidence,calling (imageId image) 0x2000,evidence {evidenceImage = Just (imageId variantImage)},calling (imageId variantImage) 0x3000]}) (Manifest [image {imageExpected = Just (digestBytes baseBytes)},variantImage] [])
  let variantLine = C.unpack (L.toStrict (encode (report variants)))
  unless (all (`isInfixOf` variantLine) ["\"adds\":[\"0x00003000\"]","\"drops\":[\"0x00002000\"]","\"base\":\"//fixture:image\""]) (H.failH ("a variant's added and dropped targets are reported against its base: " ++ variantLine))
  -- A target-set site exception: cmp r1, #0; beq; ldr r0, =0x2000 | ldr r0, [sp]; bl. The walk sees 0x2000 on one
  -- path and an unknown on the other, so the call is refused; the set {0x2000, 0x3000} holds the constant, its
  -- members are verified stock entries, and they are the call's targets, which the rows must declare.
  writeEntries root [(0x2000,0x4000)] [(0x2000,4),(0x3000,4)] []
  let partialPaths = [0xe12fff10,0xe92d4010,0xe3510000,0x0a000001,0xe59f0010,0xea000000,0xe59d0000,branch True 0x101c 0x1000,0xe8bd8010,0xe1a00000,0x2000,0x3000]
      targetSet declarations members targets = do
        let elfBytes = fixtureWithSymbols partialPaths twoPathSymbols
            exception = D.SiteException 0x101c (branch True 0x101c 0x1000) "r0 is 0x2000 or a word the caller's caller left" [] members []
        B.writeFile (root </> "fixture.elf") elfBytes
        run (withRow row {rowEvidence = [evidence,retained {evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = map GuestAddress targets,evidenceDispatchers = declarations,evidenceSiteExceptions = [exception]}]}) (Manifest [image {imageExpected = Just (digestBytes elfBytes)}] [])
  setAdmitted <- targetSet constantTarget [0x2000,0x3000] [0x2000,0x3000]
  unless (isRight setAdmitted) (H.failH ("a target set holding the walk's constants, each a verified entry, should be admitted: " ++ show setAdmitted))
  expectDispatch UnexpectedImport "12288" (targetSet constantTarget [0x2000,0x3000] [0x2000])
  expectDispatch UnboundSeam "target-set-missing:0x0000101c:0x00002000" (targetSet constantTarget [0x3000] [0x3000])
  expectDispatch UnboundSeam "target-set-not-constant-target:0x0000101c" (targetSet [D.Dispatcher dispatchSymbol 0 D.OwnedTarget Nothing] [0x2000,0x3000] [0x2000,0x3000])
  -- The variant line counts apart the members of a target set whose base sites the base reaches unjudged: the base
  -- excepts its call at 0x100c without a target set; the variant gives its call at 0x101c the set {0x2000, 0x3000}.
  let unjudgedBase sites = do
        let baseElf = fixtureWithSymbols (constantCall 0xe59d0000 0x2000) constantSymbols
            variantElf = fixtureWithSymbols partialPaths twoPathSymbols
            setVariant = image {imageId = ImageId "//fixture:variant",imageElf = ContractPath "variant.elf",imageExpected = Just (digestBytes variantElf),imageVariantOf = Just (imageId image)}
            baseException = D.SiteException 0x100c (branch True 0x100c 0x1000) "a word read from the stack" [] [] []
            variantException = D.SiteException 0x101c (branch True 0x101c 0x1000) "r0 is 0x2000 or a word the caller's caller left" [] [0x2000,0x3000] sites
        B.writeFile (root </> "fixture.elf") baseElf
        B.writeFile (root </> "variant.elf") variantElf
        C.unpack . L.toStrict . encode . report <$> run (withRow row {rowEvidence =
          [ evidence,retained {evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = [],evidenceDispatchers = constantTarget,evidenceSiteExceptions = [baseException]}
          , evidence {evidenceImage = Just (imageId setVariant)}
          , retained {evidenceImage = Just (imageId setVariant),evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = [GuestAddress 0x2000,GuestAddress 0x3000],evidenceDispatchers = constantTarget,evidenceSiteExceptions = [variantException]} ]})
          (Manifest [image {imageExpected = Just (digestBytes baseElf)},setVariant] [])
  apart <- unjudgedBase [0x100c]
  unless (all (`isInfixOf` apart) ["\"adds\":[]","\"other\":0","0x00003000"]) (H.failH ("a target set's members the base reaches at an unjudged site are counted apart: " ++ apart))
  uncounted <- unjudgedBase [0x1010]
  unless (all (`isInfixOf` uncounted) ["\"adds\":[\"0x0000","\"unjudged_in_base\":0"]) (H.failH ("a base site the base judges leaves the members in the adds: " ++ uncounted))
  -- An opaque transfer: push {r4, lr}; ldr r1, [sp, #8]; blx r1; pop {r4, pc}. The walk holds the caller's stack word
  -- for r1; a target set bound to the blx word makes its members the transfer's targets, which the rows must declare
  -- and the range rule judges.
  let transferSet word members = do
        let elfBytes = fixtureWithSymbols [0xe92d4010,0xe59d1008,0xe12fff31,0xe8bd8010] [exported 0x1000 0x10]
        B.writeFile (root </> "fixture.elf") elfBytes
        run (withRow row {rowEvidence = [evidence,retained {evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = map GuestAddress members,evidenceSiteExceptions = [D.SiteException 0x1008 word "the caller's stack word" [] members []]}]}) (Manifest [image {imageExpected = Just (digestBytes elfBytes),imageRangeEnforced = True}] [])
  coveredTransfer <- transferSet 0xe12fff31 [0x2000,0x3000]
  unless (fmap (map (M.keys . outcomeRangeJudged)) coveredTransfer == Right [[0x2000,0x3000]]) (H.failH ("an opaque transfer's target set gives its judged targets: " ++ show coveredTransfer))
  expectDispatch UnboundSeam "unused-site-exception:0x00001008" (transferSet 0xe12fff30 [0x2000,0x3000])
  -- A kernel-slot call carrying an exact constant is judged like a constant-target call, and the rows declare it.
  let slotCall literal = do
        let elfBytes = fixtureWithSymbols (constantCall literalLoad literal) constantSymbols
        B.writeFile (root </> "fixture.elf") elfBytes
        run (withRow row {rowEvidence = [evidence,retained {evidenceSymbols = [SymbolName "xm1_fixture"],evidenceTargets = [GuestAddress literal],evidenceDispatchers = [D.Dispatcher dispatchSymbol 0 (D.KernelSlot "owed") Nothing]}]}) (Manifest [image {imageExpected = Just (digestBytes elfBytes),imageRangeEnforced = True}] [])
  slotted <- slotCall 0x2000
  unless (fmap (map (M.keys . outcomeRangeJudged)) slotted == Right [[0x2000]]) (H.failH ("a kernel-slot call's exact constant is judged: " ++ show slotted))
  writeEntries root [(0x2000,0x4000)] [(0x2000,4)] []
  expectDispatch UnverifiedStockEntry "site exception target set" (targetSet constantTarget [0x2000,0x3000] [0x2000,0x3000])
  expectDispatch UnverifiedStockEntry "site exception target set" (transferSet 0xe12fff31 [0x2000,0x3000])
  expectDispatch UnverifiedStockEntry "0x00003000" (slotCall 0x3000)
  putStrLn "shim checker behavioral admission and refusal cases passed"

refusalCode :: Either Refusal a -> Maybe ErrorCode
refusalCode (Left (Refusal code _)) = Just code
refusalCode (Right _) = Nothing

rowsOf :: Either Refusal [ImageOutcome] -> Either Refusal [(ImageId,Digest,[RowOutcome])]
rowsOf = fmap (map (\outcome -> (outcomeImage outcome,outcomeDigest outcome,outcomeRows outcome)))

-- | A stock-entries file at the fixture root: code ranges, verified entries with the stack words each reads, and
-- stock words.
writeEntries :: FilePath -> [(Word32,Word32)] -> [(Word32,Int)] -> [(Word32,Word32)] -> IO ()
writeEntries root ranges entries stockWords = L.writeFile (root </> "replacement/stock-entries.json") (encode (object
  [ "schema" .= (1 :: Int)
  , "provenance" .= object ["generator" .= ("fixture" :: String), "decomp_commit" .= ("none" :: String), "images" .= ([] :: [String])]
  , "code_ranges" .= [object ["section" .= ("fixture" :: String), "start" .= hexWord a, "end" .= hexWord b] | (a,b) <- ranges]
  , "entries" .= [object ["address" .= hexWord a, "name" .= ("fixture" :: String), "c" .= ("exact" :: String), "size" .= hexWord 4, "sha256" .= replicate 64 '0', "stack_words" .= wordsRead] | (a,wordsRead) <- entries]
  , "words" .= [object ["address" .= hexWord a, "word" .= hexWord w] | (a,w) <- stockWords] ]))

fixture :: [(String,Word32)] -> B.ByteString
fixture functions = fixtureWithBindings [(name,sectionIndex,0x12) | (name,sectionIndex) <- functions]

-- | The A32 `bl` (or `b`) at `from` to `to`.
branch :: Bool -> Word32 -> Word32 -> Word32
branch link from to = (if link then 0xeb000000 else 0xea000000) .|. (fromIntegral ((fromIntegral to - fromIntegral from - 8 :: Int32) `div` 4) .&. 0xffffff)

fixtureWithBindings :: [(String,Word32,Word8)] -> B.ByteString
fixtureWithBindings = fixtureWithInstructions [0xe12fff1e]

fixtureWithInstructions :: [Word32] -> [(String,Word32,Word8)] -> B.ByteString
fixtureWithInstructions instructions functions = fixtureWithValues instructions [(name,sectionIndex,binding,0x1000) | (name,sectionIndex,binding) <- functions]

fixtureWithValues :: [Word32] -> [(String,Word32,Word8,Word32)] -> B.ByteString
fixtureWithValues instructions functions = fixtureWithSymbols instructions [(name,sectionIndex,binding,value,4 * fromIntegral (length instructions)) | (name,sectionIndex,binding,value) <- functions]

fixtureWithSymbols :: [Word32] -> [(String,Word32,Word8,Word32,Word32)] -> B.ByteString
fixtureWithSymbols instructions = fixtureWithData instructions []

-- | The fixture ELF: `.text` at 0x1000 holding the instructions, the symbols, and when `rodata` is not empty a
-- read-only `.rodata` at 0x3000 holding its words.
fixtureWithData :: [Word32] -> [Word32] -> [(String,Word32,Word8,Word32,Word32)] -> B.ByteString
fixtureWithData instructions rodata functions = B.concat [header,B.replicate (0x100 - B.length header) 0,text,names,strings,symbols,sections,dataBytes]
  where
    text = B.concat (map w32 instructions)
    dataBytes = B.concat (map w32 rodata)
    names = C.pack ("\0.text\0.shstrtab\0.strtab\0.symtab\0" ++ (if null rodata then "" else ".rodata\0"))
    strings = B.singleton 0 <> C.pack (concatMap (\(name,_,_,_,_) -> name ++ "\0") functions)
    offsets = snd (mapAccumL (\offset (name,_,_,_,_) -> (offset + length name + 1,offset)) 1 functions)
    symbols = B.replicate 16 0 <> B.concat [w32 (fromIntegral offset) <> w32 value <> w32 size <> B.pack [binding,0] <> w16 sectionIndex | (offset,(_,sectionIndex,binding,value,size)) <- zip offsets functions]
    namesAt = 0x100 + B.length text
    stringsAt = namesAt + B.length names
    symbolsAt = stringsAt + B.length strings
    sectionsAt = symbolsAt + B.length symbols
    sectionCount = if null rodata then 5 else 6 :: Int
    section :: Word32 -> Word32 -> Word32 -> Word32 -> Int -> Int -> Word32 -> Word32 -> B.ByteString
    section name kind flags address offset size link entsize = B.concat (map w32 [name,kind,flags,address,fromIntegral offset,fromIntegral size,link,0,4,entsize])
    sections = B.concat ([B.replicate 40 0,section 1 1 6 0x1000 0x100 (B.length text) 0 0,section 7 3 0 0 namesAt (B.length names) 0 0,section 17 3 0 0 stringsAt (B.length strings) 0 0,section 25 2 0 0 symbolsAt (B.length symbols) 3 16]
      ++ [section 33 1 2 0x3000 (sectionsAt + 40 * sectionCount) (B.length dataBytes) 0 0 | not (null rodata)])
    header = B.pack [0x7f,69,76,70,1,1,1] <> B.replicate 9 0 <> w16 2 <> w16 40 <> w32 1 <> w32 0x1000 <> w32 0 <> w32 (fromIntegral sectionsAt) <> w32 0 <> w16 52 <> w16 32 <> w16 0 <> w16 40 <> w16 (fromIntegral sectionCount) <> w16 2

w32 :: Word32 -> B.ByteString
w32 word = B.pack [fromIntegral (word `shiftR` shift) | shift <- [0,8,16,24]]
w16 :: Word32 -> B.ByteString
w16 = B.take 2 . w32
