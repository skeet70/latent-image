{-# LANGUAGE OverloadedStrings #-}
-- | Builds a developer experiment under experiments/NAME into a RAM-push
-- runtime: `--trampolines` writes the hook trampolines before the link, and
-- the final step turns the linked ELF into runtime.bin, the manifest and
-- experiment.json.
module Main where

import A32 (decode)
import ExperimentHook (positionIndependent, HookMode (..), HookAdmission (..), bindReplacement, bindTask1PumpCall, admitHook, entryPublications, linkedCallPublication, originalBody)
import PlaybackContract (SourceSha256 (..), playbackContract)
import ArmElf (Elf (..), Section (..), Symbol (..), SymbolKind (..), SymbolSection (..),
  parseElf, sectionAllocated, sectionWritable, sectionExecutable)
import Control.Monad (filterM, forM, forM_, unless, when)
import Data.Aeson (Value (..))
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Char (isAlphaNum, isHexDigit)
import Data.List (isPrefixOf, nub, sort)
import qualified Data.Text as T
import Data.Word (Word32)
import Numeric (readHex, showHex)
import System.Directory (doesFileExist, listDirectory)
import System.Environment (getArgs, lookupEnv)
import System.FilePath (takeExtension, (</>))
import System.Posix.Files (setFileMode)
import qualified FujiAF.Host as H
import FujiAF.JSON (encodeCanonical)
import RamPushToolchain
import qualified ExperimentCallLayout as Layout

-- | Allocation layout; transport/FujiAF/RamPush.hs `experimentPayload` holds the same numbers.
allocationBytes, codeWindowBytes :: Word32
allocationBytes = 0x8000
codeWindowBytes = 0x5000

data Image = Image { imageName :: String, imageBase :: Word32, imageBytes :: B.ByteString }

data Hook = Hook
  { hookIndex :: Int
  , hookSite :: Word32
  , hookHandler :: String
  , hookFirst :: Word32
  , hookSecond :: Word32
  , hookMode :: HookMode
  }

main :: IO ()
main = do
  arguments <- getArgs
  let (admission, args) = case arguments of
        "--emulator-only" : rest -> (EmulatorOnly, rest)
        _ -> (ObserveOnly, arguments)
  case args of
    ["--abi", experiment, id4, id5, plain] -> do
      images <- loadImages id4 id5 plain
      hooks <- readHooks admission experiment images
      let (count, setup, activation, abi) = publicationShape hooks
      putStrLn (unwords (map show [count, setup, activation, abi]))
    ["--trampolines", experiment, id4, id5, plain, output] -> do
      images <- loadImages id4 id5 plain
      hooks <- readHooks admission experiment images
      refuseBranchesIntoSecondWord images [hook | hook <- hooks, hookMode hook /= ObserveTask1PumpCall]
      B.writeFile output (C.pack (trampolineSource hooks))
      putStrLn ("experiment: " ++ show (length hooks) ++ " hooks")
    [baseText, linked, out, experiment, id4, id5, plain] -> do
      base <- parseHex "base" baseText
      images <- loadImages id4 id5 plain
      hooks <- readHooks admission experiment images
      refuseBranchesIntoSecondWord images [hook | hook <- hooks, hookMode hook /= ObserveTask1PumpCall]
      build base linked out experiment hooks
    _ -> H.failH "usage: build-experiment-ram --abi EXPERIMENT ID4 ID5 PLAIN | --trampolines EXPERIMENT ID4 ID5 PLAIN OUT.S | BASE LINKED_DIR OUT_DIR EXPERIMENT ID4 ID5 PLAIN"

publicationShape :: [Hook] -> (Int, Int, Int, Int)
publicationShape [hook] | hookMode hook == ObserveTask1PumpCall =
  (1, 0, 1, fromIntegral Layout.experimentTask1PumpCallAbiVersion)
publicationShape hooks = (2 * count, count, count, 7)
 where
  count = length hooks

parseHex :: String -> String -> IO Word32
parseHex label text = case text of
  '0' : 'x' : digits | not (null digits), length digits <= 8, all isHexDigit digits, [(value, "")] <- readHex digits -> pure (fromInteger value)
  _ -> H.failH (label ++ " must be 0x-prefixed hexadecimal: " ++ text)

loadImages :: FilePath -> FilePath -> FilePath -> IO [Image]
loadImages id4 id5 plain = do
  four <- H.readRegular (8 * 1024 * 1024) id4
  five <- H.readRegular (8 * 1024 * 1024) id5
  flat <- H.readRegular (8 * 1024 * 1024) plain
  digests <- mapM H.sha256 [four, five, flat]
  H.ensure (digests == [stockId4Sha256, stockId5Sha256, stockPlainSha256])
    "the stock 1.50 image-4, image-5 and plain decodes differ from their pinned hashes; redo step 1 of docs/experimenting-on-your-x-m1.md"
  pure [Image "image 4" 0x0061c400 four, Image "image 5" 0x00bf1a00 five, Image "plain" 0x01100000 flat]

stockId4Sha256, stockId5Sha256, stockPlainSha256 :: String
stockId4Sha256 = "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16"
stockId5Sha256 = "3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a"
stockPlainSha256 = "ee211bdaad39005b4f72e3443a76ca194905381a967cab787d6a4ef14e2d889d"

-- | The stock word at `address`, with the image holding it.
stockWord :: [Image] -> Word32 -> Maybe (String, Word32)
stockWord images address = case [image | image <- images, imageBase image <= address, toInteger address + 4 <= toInteger (imageBase image) + toInteger (B.length (imageBytes image))] of
  image : _ -> let offset = fromIntegral (address - imageBase image) in Just (imageName image, littleEndian (B.take 4 (B.drop offset (imageBytes image))))
  [] -> Nothing

littleEndian :: B.ByteString -> Word32
littleEndian bytes = sum [fromIntegral byte * 256 ^ position | (position, byte) <- zip [0 :: Int ..] (B.unpack bytes)]

readHooks :: HookAdmission -> FilePath -> [Image] -> IO [Hook]
readHooks admission experiment images = do
  document <- H.readRegular (64 * 1024) (experiment </> "hooks.json") >>= H.jsonRead
  entries <- case H.get document "hooks" of
    Array _ -> pure (H.list (H.get document "hooks"))
    _ -> H.failH "hooks.json: {\"hooks\": [{\"address\": \"0x...\", \"handler\": \"name\"}, ...]} required"
  hooks <- forM (zip [0 ..] entries) $ \(index, entry) -> do
    addressText <- text entry "address"
    handler <- text entry "handler"
    H.ensure (not (null handler) && all (\c -> isAlphaNum c || c == '_') handler) ("hook " ++ show index ++ ": handler must be a C or Rust symbol name")
    site <- parseHex ("hook " ++ show index ++ " address") addressText
    H.ensure (site .&. 3 == 0) ("hook at " ++ hex site ++ " is not word aligned")
    (image, first) <- maybe (H.failH ("hook at " ++ hex site ++ " is outside the stock image 4, image 5 and plain decodes")) pure (stockWord images site)
    (_, second) <- maybe (H.failH ("hook at " ++ hex site ++ " runs past the end of " ++ image)) pure (stockWord images (site + 4))
    mode <- case H.get entry "mode" of
      Null -> pure Observe
      String "observe" -> pure Observe
      String "observe_task1_pump_call" ->
        either H.failH pure (bindTask1PumpCall site handler first second)
      String "replace_entry" -> do
        let source = H.get entry "source"
        sourceEntry <- text source "entry" >>= parseHex "ReplaceEntry source entry"
        sourceEnd <- text source "end" >>= parseHex "ReplaceEntry source end"
        sourceHash <- SourceSha256 <$> text source "sha256"
        replacement <- either H.failH pure (bindReplacement site handler sourceEntry sourceEnd sourceHash)
        let containing = [candidate | candidate <- images, sourceEntry >= imageBase candidate
              , toInteger sourceEnd <= toInteger (imageBase candidate) + toInteger (B.length (imageBytes candidate))]
        bytes <- case containing of
          [candidate] -> pure (B.take (fromIntegral (sourceEnd - sourceEntry)) (B.drop (fromIntegral (sourceEntry - imageBase candidate)) (imageBytes candidate)))
          _ -> H.failH "ReplaceEntry requires one containing pinned stock decode"
        actual <- SourceSha256 <$> H.sha256 bytes
        H.ensure (actual == sourceHash) ("hook at " ++ hex site ++ ": ReplaceEntry source bytes differ from their pinned sha256")
        pure replacement
      _ -> H.failH "hooks.json: mode must be observe, observe_task1_pump_call or replace_entry"
    either H.failH pure (admitHook admission mode)
    when (mode == Observe) $
      forM_ [(site, first), (site + 4, second)] $ \(address, word) ->
        unless (positionIndependent (decode address word)) $
          H.failH ("hook at " ++ hex site ++ ": the instruction " ++ hex word ++ " at " ++ hex address
            ++ " reads or writes the PC or branches, so it cannot run displaced in the trampoline; hook a different address")
    pure (Hook index site handler first second mode)
  let sites = sort (map hookSite hooks)
      task1Calls = [hook | hook <- hooks, hookMode hook == ObserveTask1PumpCall]
  H.ensure (and (zipWith (\a b -> b >= a + 8) sites (drop 1 sites))) "hooks.json: hooked words overlap; hook sites must be at least 8 bytes apart"
  H.ensure (null task1Calls || length hooks == 1)
    "observe_task1_pump_call is an exact one-hook experiment identity"
  pure hooks
 where
  text value key = case H.get value key of
    String t -> pure (T.unpack t)
    _ -> H.failH ("hooks.json: every hook needs a string \"" ++ key ++ "\"")

-- | Refuses a hook whose second word is a stock B or BL target: after setup
-- that word holds the trampoline address.
refuseBranchesIntoSecondWord :: [Image] -> [Hook] -> IO ()
refuseBranchesIntoSecondWord _ [] = pure ()
refuseBranchesIntoSecondWord images hooks =
  case [ (address, target)
       | image <- images, offset <- [0, 4 .. B.length (imageBytes image) - 4]
       , let word = wordAt (imageBytes image) offset
       , word `shiftR` 28 /= 0xf, (word `shiftR` 25) .&. 7 == 5
       , let address = imageBase image + fromIntegral offset
             target = address + 8 + (signExtend24 (word .&. 0xffffff) `shiftL` 2)
       , target `elem` seconds ] of
    (address, target) : _ -> H.failH ("hook at " ++ hex (target - 4) ++ ": the stock branch at " ++ hex address
      ++ " jumps to its second instruction, which the hook replaces with data; hook a different address")
    [] -> pure ()
 where
  seconds = [hookSite hook + 4 | hook <- hooks]
  signExtend24 value = if value .&. 0x800000 /= 0 then value .|. 0xff000000 else value
  wordAt bytes offset = foldr (\k acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (offset + k))) 0 [0 .. 3]

observes :: HookMode -> Bool
observes (ReplaceEntry _) = False
observes _ = True

-- | The saved frame exposes r0-r12 and lr. A call retarget tail-transfers to the untouched callee.
trampolineSource :: [Hook] -> String
trampolineSource hooks = unlines $
  [ "@ Generated by build-experiment-ram from hooks.json.", ".syntax unified", ".arm", ".section .text.experiment_trampolines,\"ax\",%progbits" ]
  ++ concatMap trampoline [hook | hook <- hooks, observes (hookMode hook)]
 where
  trampoline hook =
    [ ".global " ++ name hook, ".type " ++ name hook ++ ",%function", ".balign 4", name hook ++ ":"
    , "    push {r0-r12, lr}", "    mrs r12, cpsr", "    push {r12, lr}", "    add r0, sp, #8"
    , "    bl " ++ hookHandler hook
    , "    pop {r12, lr}", "    msr cpsr_f, r12", "    pop {r0-r12, lr}"
    ] ++ continuation hook ++ [".size " ++ name hook ++ ", .-" ++ name hook]
  continuation hook = case hookMode hook of
    Observe ->
      [ "    .word " ++ hex (hookFirst hook), "    .word " ++ hex (hookSecond hook)
      , "    ldr pc, [pc, #-4]", "    .word " ++ hex (hookSite hook + 8) ]
    ObserveTask1PumpCall ->
      [ "    ldr pc, [pc, #-4]", "    .word " ++ hex Layout.experimentTask1PumpTarget ]
    ReplaceEntry _ -> []
  name hook = "__experiment_hook_" ++ show (hookIndex hook)

build :: Word32 -> FilePath -> FilePath -> FilePath -> [Hook] -> IO ()
build base linked out experiment hooks = do
  forM_ pinnedTools $ \(name, expected) -> do
    actual <- lookupEnv name
    unless (actual == Just expected) (H.failH ("experiment relink tool differs: " ++ name))
  H.ensure (base .&. 7 == 0 && toInteger base + toInteger allocationBytes <= 0x0b3f6e00) "experiment allocation must be 8-byte aligned inside populated DRAM"
  elf <- B.readFile (linked </> "kernel.elf") >>= either H.failH pure . parseElf
  forM_ (elfSections elf) $ \section ->
    when (sectionFlags section .&. 2 /= 0 && sectionSize section > 0) $
      H.ensure (base <= sectionAddress section && toInteger (sectionAddress section) + toInteger (sectionSize section) <= toInteger base + toInteger allocationBytes)
        ("section " ++ sectionName section ++ " lies outside the experiment's allocation; keep code and data in the standard .text, .rodata, .data and .bss sections")
  let symbol name = case [symbolValue s | s <- elfSymbols elf, symbolName s == name] of
        [value] -> pure value
        _ -> H.failH ("unique link symbol required: " ++ name)
  installer <- symbol "__ram_push_installer_start"
  install <- symbol "ram_push_install"
  rollback <- symbol "ram_push_rollback"
  status <- symbol "ram_push_status"
  table <- symbol "__ram_push_publications_start"
  tableEnd <- symbol "__ram_push_publications_end"
  codeEnd <- symbol "__experiment_code_end"
  installerEnd <- symbol "__experiment_installer_end"
  H.ensure (codeEnd <= base + codeWindowBytes)
    ("experiment code and data take " ++ show (codeEnd - base) ++ " bytes; the limit is " ++ show codeWindowBytes)
  H.ensure (installer == (base + codeWindowBytes + 31) .&. 0xffffffe0) "installer start differs from the experiment layout"
  H.ensure (installerEnd <= base + allocationBytes) "installer runs past the allocation"
  task1Symbols <- if any ((== ObserveTask1PumpCall) . hookMode) hooks then do
    let object name extent = case [s | s <- elfSymbols elf, symbolName s == name] of
          [s] | symbolKind s == ObjectSymbol && symbolSize s == extent
            , InSection index <- symbolSection s
            , [section] <- take 1 (drop index (elfSections elf))
            , sectionAllocated section && sectionWritable section && not (sectionExecutable section)
            , sectionName section `elem` [".data", ".bss"]
            , sectionAddress section <= symbolValue s
            , toInteger (symbolValue s) + toInteger extent <=
                toInteger (sectionAddress section) + toInteger (sectionSize section)
            , base <= symbolValue s
            , toInteger (symbolValue s) + toInteger extent <= toInteger base + toInteger codeWindowBytes ->
              pure (symbolValue s)
          _ -> H.failH ("exact linked Task1 object required: " ++ name)
    record <- object "DTA2_RECORD" 212
    claim <- object "DTA2_CLAIM" 4
    H.ensure (toInteger record + 212 <= toInteger claim || toInteger claim + 4 <= toInteger record)
      "Task1 record and claim overlap"
    pure (Just (record, claim))
  else pure Nothing
  let (publicationCount, _, _, _) = publicationShape hooks
  H.ensure (table >= installer && tableEnd >= table && toInteger tableEnd - toInteger table == 16 * toInteger publicationCount
    && tableEnd <= installerEnd) "publication table size differs from the actual hook vector"
  let task1Call = any ((== ObserveTask1PumpCall) . hookMode) hooks
  if task1Call then
    H.ensure (toInteger base + toInteger allocationBytes <= 0x04000000
      && (install, rollback, status) == Layout.experimentTask1PumpEntries installer
      && table == installer + Layout.experimentTask1PumpTableOffset && table .&. 7 == 0
      && installerEnd == installer + Layout.experimentTask1PumpInstallerExtent)
      "Task1 pump call installer entries, extent or table differ from the ABI 8 layout"
  else H.ensure (install - installer == 0x600) "installer entry offset differs from the shared installer layout"
  let trampoline hook = do
        target <- symbol ("__experiment_hook_" ++ show (hookIndex hook))
        H.ensure (base <= target && target < base + codeWindowBytes) "trampoline escapes the code window"
        pure target
  trampolines <- forM hooks $ \hook -> case hookMode hook of
    Observe -> trampoline hook
    ObserveTask1PumpCall -> trampoline hook
    ReplaceEntry _ -> symbol (hookHandler hook)
  forM_ hooks $ \hook -> case [s | s <- elfSymbols elf, symbolName s == hookHandler hook] of
    [s] | symbolKind s == FunctionSymbol, base <= symbolValue s, symbolValue s < codeEnd
        , observes (hookMode hook) || symbolValue s .&. 3 == 0
        , symbolValue s `notElem` [target | (observed, target) <- zip hooks trampolines, observes (hookMode observed)] -> pure ()
    _ -> H.failH ("hook at " ++ hex (hookSite hook) ++ ": handler " ++ hookHandler hook ++ " must be an aligned A32 function in the experiment's own code")
  groups <- forM (zip hooks trampolines) $ \(hook, target) -> case hookMode hook of
    ObserveTask1PumpCall -> do
      H.ensure (target == base) "Task1 pump call wrapper must start at the allocation base"
      activation <- either H.failH pure (linkedCallPublication (hookSite hook) (hookFirst hook) target)
      pure ([], [activation])
    _ -> let (setup, activation) = entryPublications (hookSite hook) (hookFirst hook) (hookSecond hook) target
         in pure ([setup], [activation])
  let setups = concatMap fst groups
      activations = concatMap snd groups
      publications = [(a, old, new, 0 :: Int) | (a, old, new) <- setups] ++ [(a, old, new, 1) | (a, old, new) <- activations]
  H.ensure (length (nub [a | (a, _, _, _) <- publications]) == length publications) "publication addresses must be distinct"
  forM_ publications $ \(address, _, _, _) ->
    H.ensure (toInteger address + 4 <= toInteger base || toInteger address >= toInteger base + toInteger allocationBytes) "a hook site lies inside the allocation"
  raw <- B.readFile (linked </> "linked.bin")
  H.ensure (B.length raw <= fromIntegral allocationBytes) "linked image exceeds the allocation"
  let tableBytes = B.concat [word32 a <> word32 old <> word32 new <> word32 (fromIntegral phase) | (a, old, new, phase) <- publications]
      runtime = overlay (raw <> B.replicate (fromIntegral allocationBytes - B.length raw) 0) (fromIntegral (table - base)) tableBytes
  runtimeHash <- H.sha256 runtime
  experimentFiles <- sort . filter ((`elem` [".rs", ".c", ".h", ".S", ".json"]) . takeExtension) <$> listDirectory experiment
  linkedObjects <- filterM (doesFileExist . (linked </>)) ["libexperiment.a", "experiment-prelinked.o"]
  sourceIdentities <- forM (map (experiment </>) experimentFiles ++ builderSources) $ \path -> do
    digest <- H.sha256 =<< B.readFile path
    pure (path, H.s digest)
  objectIdentities <- forM linkedObjects $ \name -> do
    digest <- H.sha256 =<< B.readFile (linked </> name)
    pure (name, H.s digest)
  prelinkedSources <- doesFileExist (linked </> "experiment-prelinked.sources.sha256")
  H.ensure (prelinkedSources == ("experiment-prelinked.o" `elem` linkedObjects))
    "a prelinked object needs experiment-prelinked.sources.sha256, and the listing needs a prelinked object"
  sourceDigests <- if not prelinkedSources then pure [] else do
    listing <- B.readFile (linked </> "experiment-prelinked.sources.sha256")
    H.ensure (not (null (C.lines listing))) "experiment-prelinked.sources.sha256 is empty"
    forM (C.lines listing) $ \line -> case C.words line of
      [digest, path] | B.length digest == 64 && C.all isHexDigit digest -> pure ("prelinked-source:" ++ C.unpack path, H.s (C.unpack digest))
      _ -> H.failH ("experiment-prelinked.sources.sha256 line is not sha256sum output: " ++ C.unpack line)
  let identities = sourceIdentities ++ objectIdentities ++ sourceDigests
  let entries = H.obj [("install", H.s (hex install)), ("rollback", H.s (hex rollback)), ("status", H.s (hex status))]
      manifest = H.obj
        [ ("schema", H.n 1)
        , ("source_identity", H.obj (identities ++ [("ram-push-toolchain", H.s ramPushToolchainDigest)]))
        , ("base", H.s (hex base)), ("size", H.n (toInteger allocationBytes))
        , ("runtime_sha256", H.s runtimeHash), ("entry", entries)
        , ("experiment_layout", H.obj
            ([ ("table_offset", H.s (hex (table - base)))
             , ("installer_end_offset", H.s (hex (installerEnd - base)))
             ] ++ maybe [] (\(record, claim) ->
                [ ("identity", H.s Layout.experimentTask1PumpCallIdentity)
                , ("task1_symbols", H.obj [("record", H.s (hex record)), ("claim", H.s (hex claim))])
                ]) task1Symbols))
        , ("publications", H.arr
            [ H.obj [("index", H.n index), ("phase", H.s (if phase == 0 then "setup" else "activation")), ("address", H.s (hex address)), ("old", H.s (hex old)), ("new", H.s (hex new)), ("core", H.s "unknown")]
            | (index, (address, old, new, phase)) <- zip [0 :: Integer ..] publications ]) ]
      symbols = [ (symbolName s, H.s (hex (symbolValue s)))
                | s <- elfSymbols elf, base <= symbolValue s, symbolValue s < base + codeWindowBytes
                , not (null (symbolName s)), not ("$" `isPrefixOf` symbolName s), not ("__" `isPrefixOf` symbolName s) ]
      metadata = H.obj
        [ ("schema", H.n 1), ("experiment", H.s experiment), ("base", H.s (hex base)), ("runtime_sha256", H.s runtimeHash)
        , ("hooks", H.arr [H.obj ([("address", H.s (hex (hookSite hook))), ("handler", H.s (hookHandler hook)), ("trampoline", H.s (hex target))] ++ replacementMetadata (hookMode hook)) | (hook, target) <- zip hooks trampolines])
        , ("symbols", H.obj symbols) ]
  setFileMode out 0o700
  forM_ [("runtime.bin", runtime), ("ram-push-manifest.json", encodeCanonical manifest), ("experiment.json", encodeCanonical metadata)] $ \(name, bytes) -> do
    B.writeFile (out </> name) bytes
    setFileMode (out </> name) 0o600
  when (null hooks) (putStrLn "experiment: no hooks; the payload is uploaded but nothing calls it")
  putStrLn ("experiment " ++ experiment ++ ": " ++ show (length hooks) ++ " hooks; allocation " ++ hex allocationBytes ++ "; runtime " ++ runtimeHash)
 where
  t = ramPushToolchain
  pinnedTools = [("RAM_PUSH_CLANG", toolClang t), ("RAM_PUSH_LD_LLD", toolLdLld t), ("RAM_PUSH_OBJCOPY", toolObjcopy t), ("RAM_PUSH_NM", toolNm t), ("RAM_PUSH_OBJDUMP", toolObjdump t)]

replacementMetadata :: HookMode -> [(String, Value)]
replacementMetadata Observe = []
replacementMetadata ObserveTask1PumpCall =
  [ ("mode", H.s "observe_task1_pump_call")
  , ("original_target", H.s (hex Layout.experimentTask1PumpTarget))
  ]
replacementMetadata mode@(ReplaceEntry entry) =
  let (start, end, SourceSha256 digest, _) = playbackContract entry
      body = case originalBody mode of
        Just (bodyStart, bodyEnd) -> H.obj [("start", H.s (hex bodyStart)), ("end", H.s (hex bodyEnd))]
        Nothing -> Null
  in [ ("mode", H.s "replace_entry")
     , ("source", H.obj [("entry", H.s (hex start)), ("end", H.s (hex end)), ("sha256", H.s digest)])
     , ("original_body", body) ]

builderSources :: [FilePath]
builderSources =
  [ "menu/ram_push_installer.c", "menu/ram_push_abi.h", "experiments/sdk/experiment.ld", "experiments/sdk/experiment.h"
  , "host/firmware/build-experiment-ram.sh", "host/firmware/BuildExperimentRam.hs"
  , "host/firmware/ExperimentHook.hs", "host/firmware/ExperimentCallLayout.hs" ]

word32 :: Word32 -> B.ByteString
word32 value = B.pack [fromIntegral (value `div` (256 ^ k)) | k <- [0 .. 3 :: Int]]

hex :: Word32 -> String
hex value = let digits = showHex value "" in "0x" ++ replicate (8 - length digits) '0' ++ digits

overlay :: B.ByteString -> Int -> B.ByteString -> B.ByteString
overlay bytes offset replacement = B.take offset bytes <> replacement <> B.drop (offset + B.length replacement) bytes
