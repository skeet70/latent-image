{-# LANGUAGE OverloadedStrings #-}
-- | IRQ-root depths on a stock-kernel composition (K1, its twin, K2) with the stock walker's premises
-- (StackBounds), root slots resolved, inline jump tables followed, owned timer sites classified as in
-- K1's TimerStack, and the declared sites of a sites file. A register call the premises leave unresolved is
-- walked as a no-op and listed (C1's walker skipped them the same way); a register jump left unresolved
-- ends its path.
-- Usage: nest-walk IMAGE4 FFBOOT CARRIERS OWNED_TIMER(yes|no) SITES ENTRIES [UNITS]
--   SITES: "PC TARGET..." declared targets; "ADDRESS supply BYTES" carried depths; "timer-callbacks-a TARGET..." and
--   "timer-callbacks-b TARGET..." add timer-entry callbacks to a domain's tick. ENTRIES: "NAME ADDRESS".
--   UNITS: "NAME START END" owned code extents and "gate ADDRESS" lines; given, the floating-point census (VfpCensus)
--   follows the depths.
module Main (main) where

import qualified A32
import qualified Data.Aeson as J
import Data.Bits (shiftL, (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy.Char8 as L
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import qualified Emulation.InterfaceInitializer as I
import qualified Emulation.LoaderPrefixWitness as P
import qualified Emulation.PrimaryInitializerSource as PS
import Numeric (readHex, showHex)
import Replacement.StartupArtifact.StackBounds
import Replacement.StartupArtifact.Types (Guest (..), Span (..), Target (Image4))
import StackWalk (writes)
import qualified StockStack as SS
import System.Environment (getArgs)
import VfpCensus (censusLines, readCensus)

data Carrier = Carrier Span

instance J.FromJSON Carrier where
  parseJSON = J.withObject "code carrier" $ \row -> do
    start <- row J..: "start"
    bytes <- row J..: "bytes"
    pure (Carrier (Span Image4 (Guest start) (Guest (start + bytes))))

-- | One domain's timer extent, the line-32 callback's slot call and tick, the stock tick's callback site, the
-- context lock methods and the three tick callbacks.
data Domain = Domain
  { extent :: (Word32, Word32), lineCallSite :: Word32, tickEntry :: Word32, stockCallbackSite :: Word32
  , lockMethods :: (Word32, Word32), callbacks :: [Word32] }

domains :: [Domain]
domains =
  [ Domain (0x44a50, 0x44f2c) 0x40b38 0x44d8c 0x44e58 (0x439d8, 0x43a14) [0x44318, 0x44634, 0x4beb0]
  , Domain (0xd4a10, 0xd4eec) 0xd0b38 0xd4d4c 0xd4e18 (0xd398c, 0xd39c8) [0xd42d8, 0xd45f4, 0xdbe70] ]

data SiteKind = Acquire | Release | Callback deriving (Show)

-- | An owned `blx rM`'s kind from the load that last defined rM (K1 TimerStack's rule): offset 0xc from a context
-- is the acquire method, 0x10 from a context or 8 from a lock record the release method, 4 from a popped entry its
-- callback.
classify :: SS.StockCode -> Word32 -> A32.Reg -> Either String SiteKind
classify code site = go (24 :: Int) (site - 4)
  where
    go 0 _ _ = Left ("no defining load before " ++ hex site)
    go budget at register = do
      word <- maybe (Left ("no code at " ++ hex at)) Right (SS.codeWord code at)
      case A32.decode at word of
        A32.Load (A32.Cond 14) A32.Word False rt _ (A32.OffsetImmediate offset) A32.OffsetOnly | rt == register -> case offset of
          0xc -> Right Acquire
          0x10 -> Right Release
          0x8 -> Right Release
          0x4 -> Right Callback
          _ -> Left ("unclassified load before " ++ hex site)
        A32.DataProcessing (A32.Cond 14) A32.MOV False rd _ (A32.ShiftedImmediate from A32.LSL 0) | rd == register ->
          go (budget - 1) (at - 4) from
        _ | register `elem` writes at word -> Left ("unclassified definition before " ++ hex site)
          | otherwise -> go (budget - 1) (at - 4) register

parseHex :: String -> Word32
parseHex text = case readHex (dropWhile (`elem` ("0x" :: String)) text) of
  [(n, "")] -> n
  _ -> error ("bad hex " ++ text)

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

main :: IO ()
main = do
  image4Path : imagePath : carriersPath : ownedTimerFlag : sitesPath : entriesPath : unitsPath <- getArgs
  image4 <- B.readFile image4Path
  original <- B.readFile imagePath
  carriers <- J.eitherDecodeFileStrict' carriersPath >>= either fail (pure . map (\(Carrier s) -> s))
  sites <- map words . lines <$> readFile sitesPath
  entries <- map words . lines <$> readFile entriesPath
  let ownedTimer = ownedTimerFlag == "yes"
      extentOf bytes base size = B.take size (B.drop base bytes)
      canonical = extentOf original 0x61c400 0x282800 == image4
  (storesA, _) <- either (fail . show) pure (PS.publications (extentOf original 0x40000 0xdae0))
  storesB <- either (fail . show) pure (I.originalStores (extentOf original 0xd0000 0xdaa0))
  let rootWord base = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index original (base + 0x10 + i))) 0 [0 .. 3] :: Word32
      slots = rootSlotTargets (rootWord 0x40000) [(address,value) | PS.Publication (PS.Guest address) value _ <- storesA]
                (rootWord 0xd0000) [(address,value) | I.ExpectedStore (P.Guest address) value <- storesB]
      supplied = SS.Supplied (M.fromList [(parseHex pc, SS.StackDepth (read bytes)) | [pc, "supply", bytes] <- sites])
      listedCallbacks name = [parseHex t | (key : targets) <- sites, key == name, t <- targets]
      domains' = [ domain {callbacks = callbacks domain ++ filter (`notElem` callbacks domain) (listedCallbacks key)}
                 | (domain, key) <- zip domains ["timer-callbacks-a", "timer-callbacks-b"] ]
      declaredFile = [(parseHex pc, map parseHex targets) | (pc : targets@(t : _)) <- sites, t /= "supply", take 2 pc == "0x"]
      cleared = [(0x89ec00,0xaca400), (0x1460000,0x171be40)]
      nop = B.pack [0x00, 0xf0, 0x20, 0xe3]
      patch bytes at = B.take (fromIntegral at) bytes <> nop <> B.drop (fromIntegral at + 4) bytes
      walkWith skipped = do
        let image = foldl patch original (S.toList skipped)
            loaded base size = Segment (fromIntegral base) (extentOf image base size)
            segments = [loaded 0x40000 0x20000, loaded 0xd0000 0x20000, loaded 0x61c000 0x400, loaded 0x61c400 0x282800,
                        loaded 0xaca400 0x127600, loaded 0xbf1a00 0x4f1e60, loaded 0x1100000 0x360000]
            code = stockCodeOf segments carriers
            blxSites domain = [ (address, register) | address <- [fst (extent domain), fst (extent domain) + 4 .. snd (extent domain) - 4]
                              , Just word <- [SS.codeWord code address], A32.BranchExchange (A32.Cond 14) True register <- [A32.decode address word] ]
            targetsOf domain kind = case kind of
              Acquire -> [fst (lockMethods domain)]
              Release -> [snd (lockMethods domain)]
              Callback -> callbacks domain
        ownedSites <- if ownedTimer
          then either fail pure (mapM (\domain -> mapM (\(site, register) -> (,) site <$> classify code site register) (blxSites domain)) domains')
          else pure (map (const []) domains')
        let declared = M.fromList (concat
              [ (lineCallSite domain, SS.CallbackSite [tickEntry domain] SS.DeclaredTargetsClosed)
                : (if ownedTimer then [(site, SS.CallbackSite (targetsOf domain kind) SS.DeclaredTargetsClosed) | (site, kind) <- owned]
                   else [(stockCallbackSite domain, SS.CallbackSite (callbacks domain) SS.DeclaredTargetsClosed)])
              | (domain, owned) <- zip domains' ownedSites ]
              ++ [(pc, SS.CallbackSite targets SS.DeclaredTargetsClosed) | (pc, targets) <- declaredFile])
            -- dispatch_event 0x72337c calls the callback dispatch_register_callback 0x725424 stored for the cyclic's index:
            -- the set is every constant third argument at that function's callers.
            registered = callerArguments AnyConstants segments [] 0x725424 (A32.Reg 2)
            withRegistered = maybe declared (\callbacks' -> M.insertWith (\_ old -> old) 0x723390
                                               (SS.CallbackSite (S.toList (S.fromList callbacks')) SS.DeclaredTargetsClosed) declared) registered
        indirect <- either fail pure (indirectTargetsOf segments carriers cleared slots withRegistered)
        let returning = indirect {SS.excludeFatalReports = True}
        pure (\entry -> SS.stockDepth code supplied returning (switchModelOf code) entry, code, registered)
      -- Walk every entry, adding each unresolved register call to the skipped set until none refuses on one.
      settle skipped = do
        (walk, code, registered) <- walkWith skipped
        let results = [(name, parseHex address, walk (parseHex address)) | [name, address] <- entries]
            unresolvedCalls = S.fromList [ site | (_, _, Left (SS.UnresolvedBranch site)) <- results
                                         , Just word <- [SS.codeWord code site], A32.BranchExchange _ True _ <- [A32.decode site word] ]
        if S.null unresolvedCalls || S.size skipped > 400 then pure (skipped, results, registered, walk, code) else settle (S.union skipped unresolvedCalls)
  (skipped, results, registered, walk, code) <- settle S.empty
  putStrLn ("canonical_image4 " ++ show canonical)
  putStrLn ("registered_callbacks " ++ maybe "unclosed" (unwords . map hex . S.toList . S.fromList) registered)
  mapM_ (\site -> putStrLn ("skipped " ++ hex site)) (S.toList skipped)
  mapM_ (\(name, entry, result) -> putStrLn $ case result of
          Right report -> let SS.StackDepth bytes = SS.reportDepth report
                           in name ++ " " ++ hex entry ++ " " ++ show bytes ++ " " ++ unwords (map hex (SS.reportChain report))
          Left refusal -> name ++ " " ++ hex entry ++ " refused " ++ show refusal) results
  case unitsPath of
    [path] -> readCensus path >>= mapM_ putStrLn . (\census -> censusLines code walk census results)
    _ -> pure ()
  L.putStr ""
