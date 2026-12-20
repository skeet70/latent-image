{-# LANGUAGE OverloadedStrings #-}
-- | IRQ-stack depths of the stock and owned scanout handlers on the S2 images: the stock walker over
-- the stock-role FFBOOT with the drained and dispatched callback sets declared, and the owned closure of
-- the S2 display ELF with those callbacks and every retained callee bounded by the stock walk.
-- An optional seventh argument names a JSON array of words the composed walk reads from the stock-role
-- FFBOOT instead of the owned one (S2b's guard carrier 0x64c5e0, walked at its stock depth).
module Main (main) where

import Control.Monad (forM, unless)
import qualified ArmElf as ELF
import qualified Data.Aeson as J
import Data.Aeson.Types (parseEither)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (isInfixOf, nub, sort)
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import qualified EngineStack as ES
import qualified Emulation.InterfaceInitializer as I
import qualified Emulation.LoaderPrefixWitness as P
import qualified Emulation.PrimaryInitializerSource as PS
import Numeric (showHex)
import Replacement.StartupArtifact.StackBounds
import Replacement.StartupArtifact.Types (Guest (..), Span (..), Target (Image4))
import qualified StockStack as SS
import System.Environment (getArgs)

data Carrier = Carrier Span

instance J.FromJSON Carrier where
  parseJSON = J.withObject "code carrier" $ \row -> do
    start <- row J..: "start"
    bytes <- row J..: "bytes"
    pure (Carrier (Span Image4 (Guest start) (Guest (start + bytes))))

loadCarriers :: FilePath -> IO [Span]
loadCarriers path = do
  parsed <- J.eitherDecodeFileStrict' path >>= either fail pure
  pure [span' | Carrier span' <- parsed]

-- | Callbacks the stock commit (0x6ca3e0) drained and the timing ISR dispatched on the S2 PLAY route
-- (S2Build `inputs/s2a-scanout-stock/calls.json`, `callbacks[].target`).
commitCallbacks, isrCallbacks :: [Word32]
commitCallbacks = [0x6cf2dc, 0x6d80f0, 0x73c484]
isrCallbacks = [0x6d7f30, 0x1031c54, 0x121c8f8]

-- | The register calls of the stock handlers (id4 bytes): commit's two drain loops, then the two
-- dispatch calls in each timing ISR, which read the shared slot lists at 0x917ed0.
commitSites, isrSites :: [Word32]
commitSites = [0x6caebc, 0x6caee4]
isrSites = [0x6c7044, 0x6c709c, 0x6c7274, 0x6c72cc]

-- | The scanout handler entries, then the LCD register write (Task 34, task context).
stockEntries :: [(String, Word32)]
stockEntries =
  [ ("commit_one", 0x6cb0d8), ("commit_zero", 0x6cb0c4), ("commit", 0x6ca3e0), ("isr_one", 0x6c6eb0)
  , ("isr_zero", 0x6c70e4), ("blank", 0x6cb8b4), ("scheduler_register", 0x6c7318), ("capture", 0x6c926c)
  , ("panel_register_write", 0x6d3e64) ]

-- | Loader services the IRQ vector (0x40204) calls on the IRQ stack around the handler call at 0x402d8.
vectorServices :: [Word32]
vectorServices = [0x42828, 0x427b8, 0x427d4, 0x40d50, 0x40d60, 0x427fc, 0x40b00, 0x40b24, 0x44d8c]

main :: IO ()
main = do
  arguments <- getArgs
  (image4Path, stockPath, ownedPath, carriersPath, elfPath, manifestPath, stockSitesPath) <- case arguments of
    [a, b, c, d, e, f] -> pure (a, b, c, d, e, f, Nothing)
    [a, b, c, d, e, f, g] -> pure (a, b, c, d, e, f, Just g)
    _ -> fail "usage: IMAGE4 STOCK OWNED CARRIERS ELF MANIFEST [STOCK_DEPTH_SITES]"
  image4 <- B.readFile image4Path
  stock <- B.readFile stockPath
  owned <- B.readFile ownedPath
  stockSites <- maybe (pure []) (\path -> J.eitherDecodeFileStrict' path >>= either fail pure) stockSitesPath :: IO [Word32]
  carriers <- loadCarriers carriersPath
  elf <- B.readFile elfPath >>= either fail pure . ELF.parseElf
  manifest <- J.eitherDecodeFileStrict' manifestPath >>= either fail pure
  let carrierRange = J.withObject "range" (\c -> (\low high -> Span Image4 (Guest low) (Guest high)) <$> c J..: "low" <*> c J..: "high")
      contractCarriers = J.withObject "manifest" (\o -> o J..: "contract" >>= J.withObject "contract" (\c -> c J..: "carriers" >>= mapM carrierRange))
  displayCarriers <- either fail pure (parseEither contractCarriers manifest)
  let publication = J.withObject "publication" (\p -> (,,) <$> p J..: "address" <*> p J..: "old" <*> p J..: "new")
      manifestRows = J.withObject "manifest" (\o -> o J..: "publications" >>= mapM publication)
  publications <- either fail pure (parseEither manifestRows manifest) :: IO [(Word32, Word32, Word32)]
  let extent base bytes file = B.take bytes (B.drop base file)
      wordIn file address = let b i = fromIntegral (B.index file (fromIntegral address + i)) :: Word32 in b 0 + b 1 * 0x100 + b 2 * 0x10000 + b 3 * 0x1000000
      canonical address = let b i = fromIntegral (B.index image4 (fromIntegral (address - 0x61c400) + i)) :: Word32 in b 0 + b 1 * 0x100 + b 2 * 0x10000 + b 3 * 0x1000000
  unless (B.length image4 == 0x282800 && B.length stock == 0x171be40 && B.length owned == 0x171be40) (fail "unexpected image geometry")
  unless (all (\(address, old, new) -> canonical address == old && wordIn stock address == old && wordIn owned address == new) publications)
    (fail "publication words differ from the manifest")
  unless (all (\address -> wordIn stock address == canonical address) (commitSites ++ isrSites ++ map snd stockEntries))
    (fail "stock handler bytes differ from canonical image 4")
  let loaded base bytes = Segment (fromIntegral base) (extent base bytes stock)
      segments = [loaded 0x40000 0x20000, loaded 0xd0000 0x20000, loaded 0x61c000 0x400,
                  loaded 0x61c400 0x282800, loaded 0xbf1a00 0x4f1e60, loaded 0x1100000 0x360000]
      cleared = [(0x89ec00,0xaca400), (0x1460000,0x171be40)]
      code = stockCodeOf segments carriers
      wordAt address = maybe (fail "missing loader header root") pure (SS.codeWord code address)
  rootA <- wordAt 0x40010
  rootB <- wordAt 0xd0010
  (storesA, _) <- either (fail . show) pure (PS.publications (extent 0x40000 0xdae0 stock))
  storesB <- either (fail . show) pure (I.originalStores (extent 0xd0000 0xdaa0 stock))
  let slots = rootSlotTargets rootA [(address,value) | PS.Publication (PS.Guest address) value _ <- storesA]
                rootB [(address,value) | I.ExpectedStore (P.Guest address) value <- storesB]
      declared = M.fromList ((0x44e58, SS.CallbackSite [0x44318, 0x44634, 0x4beb0] SS.DeclaredTargetsClosed)
                             : [(pc, SS.CallbackSite commitCallbacks SS.DeclaredTargetsClosed) | pc <- commitSites]
                             ++ [(pc, SS.CallbackSite isrCallbacks SS.DeclaredTargetsClosed) | pc <- isrSites])
  indirect <- either fail pure (indirectTargetsOf segments carriers cleared slots declared)
  -- The 64-bit divide wrappers 0x89bed0 (unsigned) and 0x89be8c (signed) return through an lr reloaded
  -- from their frame, which the walker does not resolve: each reserves 16 bytes (`sub sp, sp, #8;
  -- push {sp, lr}`) and calls its quotient-remainder body, 0x89bf50 and 0x89bf0c; the zero-divisor arm
  -- branches to the `bx lr` at 0x89bf90.
  let divideWords =
        [ (0x89bed8,0x1a000004), (0x89beec,0xea000027), (0x89bef0,0xe24dd008), (0x89bef4,0xe92d6000)
        , (0x89bef8,0xeb000014), (0x89befc,0xe59de004), (0x89bf00,0xe28dd008), (0x89bf04,0xe8bd000c)
        , (0x89bf08,0xe12fff1e), (0x89bf50,0xe92d43f8), (0x89bf64,0xeb000146), (0x89bf74,0xe59d3020)
        , (0x89bf84,0xe88300c0), (0x89bf88,0xe8bd43f8), (0x89bf8c,0xe12fff1e), (0x89bf90,0xe12fff1e)
        , (0x89be94,0x1a000006), (0x89beb0,0xea000036), (0x89beb4,0xe24dd008), (0x89beb8,0xe92d6000)
        , (0x89bebc,0xeb000012), (0x89bec0,0xe59de004), (0x89bec4,0xe28dd008), (0x89bec8,0xe8bd000c)
        , (0x89becc,0xe12fff1e), (0x89bf0c,0xe92d43f8) ]
  unless (all (\(pc, expected) -> SS.codeWord code pc == Just expected) divideWords) (fail "divide wrapper words changed")
  let returning = indirect {SS.excludeFatalReports = True}
      bodyDepth body = case SS.stockDepth code (SS.Supplied M.empty) returning switchModel body of
        Right report -> let SS.StackDepth child = SS.reportDepth report in pure (16 + child)
        Left refusal -> fail ("divide body " ++ show body ++ ": " ++ show refusal)
  divider <- bodyDepth 0x89bf50
  signedDivider <- bodyDepth 0x89bf0c
  let supplied = SS.Supplied (M.fromList [(0x89bed0, SS.StackDepth divider), (0x89be8c, SS.StackDepth signedDivider)])
      walk targets entry = SS.stockDepth code supplied targets switchModel entry
      stockRows targets = [describe name entry (walk targets entry) | (name, entry) <- stockEntries]
        ++ [describe "commit_callback" entry (walk targets entry) | entry <- commitCallbacks]
        ++ [describe "isr_callback" entry (walk targets entry) | entry <- isrCallbacks]
        ++ [describe "vector_service" entry (walk targets entry) | entry <- vectorServices]
      depthOf targets entry = either (const Nothing) (\report -> let SS.StackDepth bytes = SS.reportDepth report in Just bytes) (walk targets entry)
  -- Owned closure.
  let symbolValue name = [ELF.symbolValue symbol | symbol <- ELF.elfSymbols elf, ELF.symbolName symbol == name]
  [bodyStart] <- pure (symbolValue "__display_body_start")
  [bodyEnd] <- pure (symbolValue "__display_body_end")
  let inRuntime address = bodyStart <= address && address < bodyEnd
      ownedRoots = filter (not . null . symbolValue)
                   [ "xm1_scanout_commit_one", "xm1_scanout_commit_zero", "xm1_scanout_commit", "xm1_scanout_isr_one"
                   , "xm1_scanout_isr_zero", "xm1_scanout_blank", "xm1_scanout_scheduler_register", "xm1_scanout_capture"
                   , "xm1_scanout_capture_body", "xm1_scanout_panel_register_write" ]
  inventories <- forM ownedRoots $ \root -> either (fail . ((root ++ ": ") ++) . show) (pure . (,) root) (ES.stackEdges elf inRuntime Nothing root)
  let registerSites = nub (concat [ES.inventoryRegisters inventory | (_, inventory) <- inventories])
      directRetained = sort (nub [ES.directTarget site | (_, inventory) <- inventories, site <- ES.inventoryDirect inventory])
      siteTargets site
        | "drain_completions" `isInfixOf` ES.transferSymbol site = Just commitCallbacks
        | "dispatch" `isInfixOf` ES.transferSymbol site = Just isrCallbacks
        | otherwise = Nothing
      retained = sort (nub (directRetained ++ commitCallbacks ++ isrCallbacks))
      bounds = [(address, bytes) | address <- retained, Just bytes <- [depthOf returning address]]
      table = J.object
        [ "schema" J..= (1 :: Int), "retained_reserve" J..= J.Null
        , "sites" J..= [J.object ["symbol" J..= ES.transferSymbol site, "offset" J..= ES.transferOffset site
                        , "evidence" J..= ("S2 PLAY route callback census" :: String)
                        , "targets" J..= [J.object ["retained" J..= target] | target <- targets]]
                       | site <- registerSites, Just targets <- [siteTargets site]]
        , "retained_bounds" J..= [J.object ["target" J..= address, "bytes" J..= bytes, "evidence" J..= ("stock walk, returning paths" :: String)] | (address, bytes) <- bounds] ]
  stackTable <- either fail pure (parseEither ES.parseStackTable table)
  let ownedRows = [ownedResult root (ES.closurePath <$> ES.stackClosure elf inRuntime stackTable root) | root <- ownedRoots]
      ownedDirect = [ownedResult root (ES.stackPath elf inRuntime root) | root <- ownedRoots]
  -- Second pass on the owned image: a retained callee that reaches a published entry (0x6d80f0 calls
  -- 0x6c7318) takes the owned entry's first-pass depth there; the old bodies are owned ranges.
  let firstPass = M.fromList [(root, ES.pathBytes (ES.closurePath closure)) | root <- ownedRoots, Right closure <- [ES.stackClosure elf inRuntime stackTable root]]
      published = M.fromList [(entry, SS.StackDepth bytes) | (name, entry) <- stockEntries, Just bytes <- [M.lookup ("xm1_scanout_" ++ name) firstPass]]
      -- The bank [0xaca400, 0xbf1a00) is walked as composed bytes: owned units a retained path reaches there (K2's queue
      -- bodies behind the loader-A stubs) count at their own depth.
      stockWord file site = let at = fromIntegral site in B.take at file <> B.take 4 (B.drop at stock) <> B.drop (at + 4) file
      composed = foldl stockWord owned stockSites
      ownedSegments = [Segment (fromIntegral base) (extent base bytes composed) | (base, bytes) <- [(0x40000, 0x20000), (0xd0000, 0x20000), (0x61c000, 0x400), (0x61c400, 0x282800), (0xaca400, 0x127600), (0xbf1a00, 0x4f1e60), (0x1100000, 0x360000)]]
      ownedCode = stockCodeOf ownedSegments (carriers ++ displayCarriers)
      composedWalk entry = SS.stockDepth ownedCode (SS.Supplied (M.union published (let SS.Supplied m = supplied in m))) returning switchModel entry
      composedBounds = [(address, bytes) | address <- retained, Right report <- [composedWalk address], let SS.StackDepth bytes = SS.reportDepth report]
      composedTable = J.object
        [ "schema" J..= (1 :: Int), "retained_reserve" J..= J.Null
        , "sites" J..= [J.object ["symbol" J..= ES.transferSymbol site, "offset" J..= ES.transferOffset site
                        , "evidence" J..= ("S2 PLAY route callback census" :: String)
                        , "targets" J..= [J.object ["retained" J..= target] | target <- targets]]
                       | site <- registerSites, Just targets <- [siteTargets site]]
        , "retained_bounds" J..= [J.object ["target" J..= address, "bytes" J..= bytes, "evidence" J..= ("composed-image walk, returning paths" :: String)] | (address, bytes) <- composedBounds] ]
  composedStack <- either fail pure (parseEither ES.parseStackTable composedTable)
  let composedRows = [ownedResult root (ES.closurePath <$> ES.stackClosure elf inRuntime composedStack root) | root <- ownedRoots]
      composedRetained = [describe "composed_retained" address (composedWalk address) | address <- retained]
  L.putStr (J.encode (J.object
    [ "divide_wrapper_bytes" J..= [divider, signedDivider]
    , "stock_all_paths" J..= stockRows indirect
    , "stock_returning_paths" J..= stockRows returning
    , "irq_preemption_bytes" J..= map (either (\reason -> J.object ["refusal" J..= reason]) (\bytes -> J.object ["bytes" J..= bytes]) . irqPreemptionPeak code indirect) [0x40000, 0xd0000]
    , "irq_entry_frame" J..= map (either (\reason -> J.object ["refusal" J..= reason]) (\bytes -> J.object ["bytes" J..= bytes]) . irqEntryFrame code) [0x40000, 0xd0000]
    , "owned_register_sites" J..= [J.object ["symbol" J..= ES.transferSymbol site, "offset" J..= ES.transferOffset site, "address" J..= hex (ES.transferAddress site)
                                   , "register" J..= show (ES.transferRegister site), "links" J..= ES.transferLinks site, "declared" J..= fmap (map hex) (siteTargets site)] | site <- registerSites]
    , "owned_retained_targets" J..= map hex directRetained
    , "retained_bounds" J..= [J.object ["target" J..= hex address, "bytes" J..= bytes] | (address, bytes) <- bounds]
    , "owned_closure" J..= ownedRows
    , "composed_retained" J..= composedRetained
    , "composed_closure" J..= composedRows
    , "owned_direct_only" J..= ownedDirect ]) <> "\n")
  where
    hex value = "0x" ++ showHex value ""
    describe :: String -> Word32 -> Either SS.StackRefusal SS.StackReport -> J.Value
    describe name entry (Left refusal) = J.object ["name" J..= name, "entry" J..= hex entry, "refusal" J..= show refusal]
    describe name entry (Right report) = let SS.StackDepth bytes = SS.reportDepth report in J.object
      ["name" J..= name, "entry" J..= hex entry, "bytes" J..= bytes, "chain" J..= map hex (SS.reportChain report),
       "conditions" J..= map show (foldr (:) [] (SS.reportConditions report)),
       "entered" J..= map hex (SS.reportEntered report)]
    ownedResult :: String -> Either ES.StackRefusal ES.StackPath -> J.Value
    ownedResult root (Left refusal) = J.object ["root" J..= root, "refusal" J..= show refusal]
    ownedResult root (Right path) = J.object ["root" J..= root, "bytes" J..= ES.pathBytes path,
      "frames" J..= [J.object ["symbol" J..= ES.frameSymbol frame, "entry" J..= hex (ES.frameEntry frame), "bytes" J..= ES.frameBytes frame] | frame <- ES.pathFrames path]]
