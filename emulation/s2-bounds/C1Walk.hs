-- Stack depth of entries in a composed image whose kernel is owned and relinked into the loaders (C1), walked as
-- raw A32 with StockStack. Register branches resolve only through the declared sites file.
-- Root-table slots resolve to the stock publication's targets, read from the stock loaders (C1 keeps its carrier
-- entries at the stock addresses).
-- Usage: c1-walk FFBOOT STOCK_LOADER_A STOCK_LOADER_B SITES ENTRIES [UNITS]
--   UNITS: "NAME START END" code extents and "gate ADDRESS" lines; given, every register call no site resolves is
--   walked as a no-op and listed ("skipped"), as NestWalk does, and the floating-point census (VfpCensus) follows.
--   SITES: lines "PC TARGET..." (hex) for a register branch; "PC end" for an instruction that loads sp for a task
--   switch (the path ends there); "PC restore" for an `msr cpsr` that restores a CPSR the same function saved, walked
--   as a no-op; "PC skip" for a register call left unresolved and walked as a no-op; "ADDRESS supply BYTES" for an
--   entry whose depth is carried from elsewhere.
--   ENTRIES: lines "NAME ADDRESS" (hex).
module Main (main) where

import qualified A32
import qualified Emulation.InterfaceInitializer as I
import qualified Emulation.LoaderPrefixWitness as P
import qualified Emulation.PrimaryInitializerSource as PS
import Replacement.StartupArtifact.StackBounds (rootSlotTargets)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (readHex, showHex)
import qualified StockStack as SS
import System.Environment (getArgs)
import VfpCensus (censusLines, readCensus)

hex :: Word32 -> String
hex v = "0x" ++ showHex v ""

parseHex :: String -> Word32
parseHex text = case readHex (dropWhile (`elem` "0x") text) of
  [(n, "")] -> n
  _ -> error ("bad hex " ++ text)

main :: IO ()
main = do
  imagePath : stockAPath : stockBPath : sitesPath : entriesPath : unitsPath <- getArgs
  original <- B.readFile imagePath
  stockA <- B.readFile stockAPath
  stockB <- B.readFile stockBPath
  (storesA, _) <- either (fail . show) pure (PS.publications stockA)
  storesB <- either (fail . show) pure (I.originalStores stockB)
  let rootWord bytes = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (0x10 + i))) 0 [0 .. 3] :: Word32
      slots = rootSlotTargets (rootWord stockA) [(address, value) | PS.Publication (PS.Guest address) value _ <- storesA]
                (rootWord stockB) [(address, value) | I.ExpectedStore (P.Guest address) value <- storesB]
  sites <- map words . lines <$> readFile sitesPath
  let wordAt at = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index original (fromIntegral at + i))) 0 [0 .. 3] :: Word32
      kernel = [0x40000, 0x40004 .. 0x4fffc] ++ [0xd0000, 0xd0004 .. 0xdfffc]
      decoded at = A32.decode at (wordAt at)
      -- An `msr cpsr` from a register the previous instruction loaded from the frame restores a CPSR saved there; one
      -- after `bfi rX, rY, #7, #1` changes only the I bit.
      msrFrom at = [r | r <- [0 .. 12], wordAt at `elem` [0xe129f000 + r, 0xe121f000 + r]]
      frameLoad at r = case decoded (at - 4) of
        A32.Load _ A32.Word False rt base (A32.OffsetImmediate _) A32.OffsetOnly -> base `elem` [A32.sp, A32.Reg 11] && rt == A32.Reg (fromIntegral r)
        _ -> False
      irqBitInsert at r = let w = wordAt (at - 4)
                           in w .&. 0xffe00070 == 0xe7c00010 && (w `shiftR` 16) .&. 0x1f == 7 && (w `shiftR` 7) .&. 0x1f == 7
                                && (w `shiftR` 12) .&. 0xf == r
      autoRestores = [at | at <- kernel, r <- msrFrom at, frameLoad at r || irqBitInsert at r]
      -- `mov sp, #imm` and `ldr sp, [rX, #k]` in the kernel load an idle or task stack: a task switch.
      autoEnds = [at | at <- kernel, case decoded at of
                     A32.DataProcessing (A32.Cond 14) A32.MOV _ rd _ (A32.Immediate _) -> rd == A32.sp
                     A32.Load (A32.Cond 14) A32.Word False rt base (A32.OffsetImmediate _) A32.OffsetOnly -> rt == A32.sp && base /= A32.sp
                     _ -> False]
      -- A `blx rX` whose rX the nearest earlier write within four instructions loaded from a pc-relative literal.
      literalCall at = case decoded at of
        A32.BranchExchange (A32.Cond 14) True r -> back r (1 :: Word32)
        _ -> Nothing
        where
          back r n
            | n > 4 = Nothing
            | otherwise = case decoded (at - 4 * n) of
                A32.Load (A32.Cond 14) A32.Word False rt base (A32.OffsetImmediate k) A32.OffsetOnly
                  | rt == r && base == A32.pc -> Just (wordAt (fromIntegral (fromIntegral (at - 4 * n + 8) + k)))
                A32.Branch {} -> Nothing
                A32.BranchExchange {} -> Nothing
                candidate | r `elem` writtenBy candidate -> Nothing
                          | otherwise -> back r (n + 1)
      writtenBy instruction = case instruction of
        A32.DataProcessing _ _ _ rd _ _ -> [rd]
        A32.Load _ _ _ rt _ _ _ -> [rt]
        A32.LoadMultiple _ _ _ _ regs -> regs
        A32.MoveWide _ rd _ -> [rd]
        A32.MoveTop _ rd _ -> [rd]
        _ -> []
      autoCalls = [(at, target) | at <- kernel, Just target <- [literalCall at]]
      restores = map fromIntegral (autoRestores ++ [parseHex pc | (pc : kind : _) <- sites, kind `elem` ["restore", "skip"]]) :: [Int]
      nop = B.pack [0x00, 0xf0, 0x20, 0xe3]
      patched skipped = foldl (\bytes at -> B.take at bytes <> nop <> B.drop (at + 4) bytes) original (restores ++ map fromIntegral (S.toList skipped))
  mapM_ (\(SS.SlotOffset offset, targets) -> putStrLn ("slot " ++ hex offset ++ " " ++ unwords (map hex targets))) (M.toList slots)
  mapM_ (\at -> putStrLn ("restore " ++ hex at)) autoRestores
  mapM_ (\at -> putStrLn ("end " ++ hex at)) autoEnds
  mapM_ (\(at, target) -> putStrLn ("literal-call " ++ hex at ++ " " ++ hex target)) autoCalls
  entries <- map words . lines <$> readFile entriesPath
  let codeOf skipped =
        let image = patched skipped
            segment base bytes = (base, B.take (fromIntegral bytes) (B.drop (fromIntegral base) image))
         in SS.stockCode [segment 0x40000 0x20000, segment 0xd0000 0x20000, segment 0x61c000 0x2a0000,
                          segment 0x89c000 0x6000, segment 0xab0000 0x141a00, segment 0xbf1a00 0x4f1e60, segment 0x1100000 0x360000] []
      declared = M.fromList ([(at, SS.CallbackSite [target] SS.DeclaredTargetsClosed) | (at, target) <- autoCalls]
                             ++ [(parseHex pc, SS.CallbackSite (map parseHex targets) SS.DeclaredTargetsClosed) | (pc : targets@(t : _)) <- sites, t `notElem` ["end", "restore", "skip", "supply"]])
      supplied = SS.Supplied (M.fromList [(parseHex pc, SS.StackDepth (read bytes)) | [pc, "supply", bytes] <- sites])
      switches = SS.noSwitches {SS.switchEnds = S.fromList (autoEnds ++ [parseHex pc | [pc, "end"] <- sites])}
      indirect = SS.IndirectTargets { SS.rootTable = 0x96bd20, SS.rootSlots = slots, SS.callbackSites = declared, SS.contextLocks = []
                                    , SS.loadedWords = const Nothing, SS.supervisorEntries = [], SS.excludeFatalReports = True }
      run skipped =
        let code = codeOf skipped
            walk = SS.stockDepth code supplied indirect switches
         in (code, walk, [(name, parseHex address, walk (parseHex address)) | [name, address] <- entries])
      settle skipped =
        let (code, walk, results) = run skipped
            unresolved = S.fromList [ site | (_, _, Left (SS.UnresolvedBranch site)) <- results
                                    , Just word <- [SS.codeWord code site], A32.BranchExchange _ True _ <- [A32.decode site word] ]
         in if S.null unresolved || S.size skipped > 400 then (skipped, code, walk, results) else settle (S.union skipped unresolved)
      (skippedSites, code, walk, results) = if null unitsPath then let (c, w, rs) = run S.empty in (S.empty, c, w, rs) else settle S.empty
  mapM_ (\site -> putStrLn ("skipped " ++ hex site)) (S.toList skippedSites)
  mapM_ (\(name, entry, result) -> putStrLn $ case result of
            Right report -> let SS.StackDepth bytes = SS.reportDepth report
                             in name ++ " " ++ hex entry ++ " " ++ show bytes ++ " " ++ unwords (map hex (SS.reportChain report))
            Left refusal -> name ++ " " ++ hex entry ++ " refused " ++ show refusal) results
  case unitsPath of
    [path] -> readCensus path >>= mapM_ putStrLn . (\census -> censusLines code walk census results)
    _ -> pure ()
