{-# LANGUAGE OverloadedStrings #-}
-- | Static stack depths of the five domain-A wait helpers and every entry that calls them (the K2 pool, K3
-- semaphore and K4 flag entries, the stock task services and mailboxes), the line-32 tick callback and the IRQ
-- preemption peak on the K5 stock-role twin, on K4 (stock helpers) and on K5 (K4 with loader A's owned helpers),
-- each walked by the stock walker.
-- Arguments: image4, twin FFBOOT, K4 FFBOOT, K5 FFBOOT, carriers.json (code carriers {start, bytes}).
module Main (main) where

import Control.Monad (unless)
import qualified A32
import qualified Data.Aeson as J
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import qualified Emulation.InterfaceInitializer as I
import qualified Emulation.LoaderPrefixWitness as P
import qualified Emulation.PrimaryInitializerSource as PS
import Numeric (showHex)
import Replacement.StartupArtifact.StackBounds
import Replacement.StartupArtifact.Types (Guest (..), Span (..), Target (Image4))
import StackWalk (writes)
import qualified StockStack as SS
import System.Environment (getArgs)

data Carrier = Carrier Span

instance J.FromJSON Carrier where
  parseJSON = J.withObject "code carrier" $ \row -> do
    start <- row J..: "start"
    bytes <- row J..: "bytes"
    pure (Carrier (Span Image4 (Guest start) (Guest (start + bytes))))

-- | One domain's walked entries, the owned code ranges whose `blx` sites the owned roles declare (K1's timer extent,
-- then K2's, K3's, K4's and K5's banks and runs), the line-32 callback with its published-slot call, the stock tick's
-- callback site, the lock methods owner contexts install, the three tick callbacks and K1's tick entry.
data Domain = Domain
  { domainName :: String, entries :: [(String, Word32)], ownedRanges' :: [(Word32, Word32)], lineCallback :: (Word32, Word32)
  , stockCallbackSite :: Word32, lockMethods :: [Word32], callbacks :: [Word32], cyclicHandlerSite :: Word32, loaderBase :: Word32
  , tickEntry :: Word32 }

domains :: [Domain]
domains =
  [ Domain "a"
      [ ("helper_arm", 0x444e4), ("helper_release", 0x44568), ("helper_forced_release", 0x44744)
      , ("helper_enqueue", 0x44800), ("helper_timed_enqueue", 0x448e4)
      , ("fixed_pool_get", 0x4b480), ("fixed_pool_timed_get", 0x4b814), ("fixed_pool_release", 0x4bab8)
      , ("semaphore_signal", 0x47604), ("semaphore_interrupt_signal", 0x47844), ("semaphore_wait", 0x47a54)
      , ("semaphore_timed_wait", 0x47dd0)
      , ("flag_set", 0x4813c), ("flag_interrupt_set", 0x4839c), ("flag_wait", 0x486f8), ("flag_timed_wait", 0x48b30)
      , ("task_terminate", 0x454f0), ("task_change_priority", 0x4582c), ("task_sleep", 0x45cd4), ("task_timed_sleep", 0x45e54)
      , ("task_wake", 0x46004), ("task_interrupt_wake", 0x46200), ("task_release_wait", 0x46534)
      , ("task_interrupt_release_wait", 0x467b4)
      , ("mailbox_send", 0x4aa44), ("mailbox_receive", 0x4ad48), ("mailbox_timed_receive", 0x4b0e4) ]
      [ (0x44a50, 0x44f2c), (0xb10c00, 0xb18000), (0x48edc, 0x4a9bc), (0x4d49c, 0x4d5bc), (0x411cc, 0x412bc), (0x4b41c, 0x4bd4c)
      , (0x4d6c4, 0x4d818), (0xb19000, 0xb1a000), (0x47604, 0x48044), (0x4d2a8, 0x4d39c)
      , (0xb1b000, 0xb1e000), (0x480cc, 0x48e38), (0x4d39c, 0x4d49c)
      , (0xb1f000, 0xb20000), (0x444e4, 0x44634), (0x44744, 0x449c0) ]
      (0x40b24, 0x40b38) 0x44e58 [0x439d8, 0x43a14] [0x44318, 0x44634, 0x4beb0] 0x4bf08 0x40000 0x44d8c ]

data SiteKind = Acquire | Release | Callback deriving (Show)

-- | An owned `blx rM`'s kind from the load that last defined rM, following `mov` copies backward: offset 0xc
-- from a context is the acquire method, 0x10 from a context or 8 from a lock record the release method, 4 from
-- a popped entry its callback.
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

main :: IO ()
main = do
  [image4Path, stockPath, k4Path, ownedPath, carriersPath] <- getArgs
  image4 <- B.readFile image4Path
  stock <- B.readFile stockPath
  k4 <- B.readFile k4Path
  owned <- B.readFile ownedPath
  carriers <- J.eitherDecodeFileStrict' carriersPath >>= either fail (pure . map (\(Carrier s) -> s))
  unless (B.length image4 == 0x282800 && all ((== 0x171be40) . B.length) [stock, k4, owned]) (fail "unexpected image geometry")
  stockRole <- role "stock" stock carriers False
  k4Role <- role "k4" k4 carriers True
  ownedRole <- role "owned" owned carriers True
  L.putStr (J.encode (J.object ["cyclic_handler" J..= ("the application handler cyclic_expire calls (A 0x4bf08, B 0xdbec8) is declared with no target in every role" :: String)
    , "stock" J..= stockRole, "k4" J..= k4Role, "owned" J..= ownedRole]) <> "\n")

role :: String -> B.ByteString -> [Span] -> Bool -> IO J.Value
role name image carriers ownedCode = do
  let extentOf base bytes = B.take bytes (B.drop base image)
      loaded base bytes = Segment (fromIntegral base) (extentOf base bytes)
      segments = [loaded 0x40000 0x20000, loaded 0xd0000 0x20000, loaded 0x61c000 0x400,
                  loaded 0x61c400 0x282800, loaded 0xaca400 0x127600, loaded 0xbf1a00 0x4f1e60, loaded 0x1100000 0x360000]
      cleared = [(0x89ec00,0xaca400), (0x1460000,0x171be40)]
      code = stockCodeOf segments carriers
      wordAt address = maybe (fail ("no code at " ++ hex address)) pure (SS.codeWord code address)
  rootA <- wordAt 0x40010
  rootB <- wordAt 0xd0010
  (storesA, _) <- either (fail . show) pure (PS.publications (extentOf 0x40000 0xdae0))
  storesB <- either (fail . show) pure (I.originalStores (extentOf 0xd0000 0xdaa0))
  let slots = rootSlotTargets rootA [(address,value) | PS.Publication (PS.Guest address) value _ <- storesA]
                rootB [(address,value) | I.ExpectedStore (P.Guest address) value <- storesB]
      -- K3's and K4's ranges hold owned code when A's semaphore signal and flag set entries, respectively, are
      -- branches; K5's when the release entry is its stub's first word, `movw r12, #8`.
      branchAt address = maybe False (\word -> word .&. 0xff000000 == 0xea000000) (SS.codeWord code address)
      unstaged = [range | not (branchAt 0x47604), range <- [(0xb19000, 0xb1a000), (0x47604, 0x48044), (0x4d2a8, 0x4d39c)]]
        ++ [range | not (branchAt 0x4813c), range <- [(0xb1b000, 0xb1e000), (0x480cc, 0x48e38), (0x4d39c, 0x4d49c)]]
        ++ [range | SS.codeWord code 0x44568 /= Just 0xe300c008, range <- [(0xb1f000, 0xb20000), (0x444e4, 0x44634), (0x44744, 0x449c0)]]
      blxSites domain = [ (address, register) | range@(low, high) <- ownedRanges' domain, range `notElem` unstaged
                        , address <- [low, low + 4 .. high - 4]
                        , Just word <- [SS.codeWord code address], A32.BranchExchange (A32.Cond 14) True register <- [A32.decode address word] ]
      targets domain kind = case (kind, lockMethods domain) of
        (Acquire, [acquire, _]) -> [acquire]
        (Release, [_, release]) -> [release]
        _ -> callbacks domain
  ownedSites <- if ownedCode
    then either fail pure (mapM (\domain -> mapM (\(site, register) -> (,) site <$> classify code site register) (blxSites domain)) domains)
    else pure (map (const []) domains)
  let declared = M.fromList (concat
        [ [(snd (lineCallback domain), SS.CallbackSite [tickEntry domain] SS.DeclaredTargetsClosed)
          , (cyclicHandlerSite domain, SS.CallbackSite [] SS.DeclaredTargetsClosed)]
          ++ (if ownedCode
                then [(site, SS.CallbackSite (targets domain kind) SS.DeclaredTargetsClosed) | (site, kind) <- sites]
                else [(stockCallbackSite domain, SS.CallbackSite (callbacks domain) SS.DeclaredTargetsClosed)])
        | (domain, sites) <- zip domains ownedSites ])
  indirect <- either fail pure (indirectTargetsOf segments carriers cleared slots declared)
  let returning = indirect {SS.excludeFatalReports = True}
      walk entry = SS.stockDepth code (SS.Supplied M.empty) returning switchModel entry
      row label entry = describe label entry (walk entry)
      peak domain = either (\reason -> J.object ["refusal" J..= reason]) (\bytes -> J.object ["bytes" J..= bytes])
        (irqPreemptionPeak code indirect (loaderBase domain))
  pure (J.object
    [ "role" J..= name
    , "domains" J..= [ J.object
        [ "domain" J..= domainName domain
        , "declared_sites" J..= (if ownedCode then [J.object ["site" J..= hex site, "kind" J..= show kind] | (site, kind) <- sites]
                                  else [J.object ["site" J..= hex (stockCallbackSite domain), "kind" J..= ("Callback" :: String)]])
        , "entries" J..= [row label entry | (label, entry) <- entries domain]
        , "tick_callback" J..= row "line32_callback" (fst (lineCallback domain))
        , "irq_preemption" J..= peak domain ]
      | (domain, sites) <- zip domains ownedSites ] ])

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

describe :: String -> Word32 -> Either SS.StackRefusal SS.StackReport -> J.Value
describe name entry (Left refusal) = J.object ["name" J..= name, "entry" J..= hex entry, "refusal" J..= show refusal]
describe name entry (Right report) = let SS.StackDepth bytes = SS.reportDepth report in J.object
  ["name" J..= name, "entry" J..= hex entry, "bytes" J..= bytes, "chain" J..= map hex (SS.reportChain report),
   "conditions" J..= map show (foldr (:) [] (SS.reportConditions report))]
