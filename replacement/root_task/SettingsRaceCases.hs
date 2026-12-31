-- | The property service, and the owned menu's copy of it, while another writer changes the settings bank between two of its own accesses. A halfword read
-- returns the old or the new value, and a write keeps the change a neighbour made to the same byte. The control image must
-- fail both.
module Main (main) where

import Control.Monad (forM, unless)
import qualified Data.ByteString as B
import Data.Maybe (listToMaybe)
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.OwnedCase
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import System.Environment (getArgs)
import System.FilePath ((</>))

-- | The runner changes the watched word before each read at its address.
data Case = Case
  { name :: String
  , code :: (Word32, Word32)
  , entry :: Word32
  , arguments :: [Word32]
  , watched :: (Word32, Word32)
  , change :: CaseRegion -> CaseRegion
  , shared :: Word32
  , callees :: [(Word32, [Word32])]  -- ^ stand-ins for what the code calls, and the tables it finds them through
  , keeps :: N.NativeObservation -> Bool }

serviceCode, menuCode :: (Word32, Word32)
serviceCode = (0x61d000, 0x630000)
menuCode = (0xaf2600, 0xb105b0)

bank, bankEnd, sentinel, stackTop :: Word32
bank = 0x96cc00
bankEnd = 0x96d000
sentinel = 0x1f00000
stackTop = 0xa25400

cases :: [Case]
cases = neighbour :
  [ Case ("halfword-" ++ show property) serviceCode 0x61e110 [property, 0, 0, 0] (at, start) (withCountingTimer step 65536 []) 0x96cc98 []
      (\outcome -> N.lookupRegister N.R0 outcome `elem` [Just (start + fromIntegral (step * reads')) | reads' <- [0 .. 4]])
  | (property, at) <- [(0x5f, 0x96cc7c), (0x1ca, 0x96cc78), (0x1cb, 0x96cda4), (0x27c, 0x96cc64)] ]
  where
    (start, step) = (250, 257)  -- a read of the low byte changes both
    -- Property 0x111 owns bits 5 to 7 of the byte at 0x96cc98 and 0x115 the rest. The change comes as the service reads
    -- its saved copy at 0x89ec34.
    neighbour = Case "neighbour" serviceCode 0x624694 [0x111, 1, 0, 1] (0x89ec34, 1) (withCountingTimer 1 2 [TimerStore 1 (N.GuestAddress 0x96cc98) 0x1f]) 0x96cc98 []
      (\outcome -> wordAt 0x96cc98 outcome == Just 0x3f)

-- | The menu's `write_property`. The menu writes 0x285, whose saved copy at 0x89ec66 the counting word cannot watch. 0x1d3 has
-- the same field, bits 0 to 4, at 0x96ccb8, where 0x1f5 owns the rest.
menuCases :: [Case]
menuCases = [Case "menu-neighbour" menuCode 0xaf4e34 [0x1d3, 1] (0x89ec54, 1) (withCountingTimer 1 2 [TimerStore 1 (N.GuestAddress 0x96ccb8) 0xe0]) 0x96ccb8 kernel
  (\outcome -> wordAt 0x96ccb8 outcome == Just 0xe1)]
  where
    -- The bank selection returns 0. The kernel's slot table answers core 0, Task 1, and success for the semaphore.
    kernel = [(0x6439e0, returning 0xe3a00000), (stub, concatMap returning [0xe3a00000, 0xe3a00001]), (0x96bd20, [table]), (0x93e784, [0])]
      ++ [(table + slot, [stub + offset]) | (slot, offset) <- [(0x6c, 0), (0x7c, 0), (0x16c, 8), (0x1618, 0)]]
    returning load = [load, 0xe12fff1e]
    stub = 0x1f10000
    table = 0x1f20000

wordAt :: Word32 -> N.NativeObservation -> Maybe Word32
wordAt at outcome = listToMaybe [readWordAt bytes (fromIntegral (at - low)) | (N.RegionId title, bytes) <- N.nativeMemory outcome
  , ("data", low) <- [splitTitle title], low <= at, at < low + fromIntegral (B.length bytes)]
  where splitTitle title = case break (== '-') title of (kind, '-' : digits) -> (kind, read digits); (kind, _) -> (kind, 0)

spec :: B.ByteString -> Case -> CaseSpec
spec boot c = CaseSpec
  { caseId = name c
  , caseProvenance = "Settings code of a staged FFBOOT"
  , caseExclusion = if null (callees c) then "No kernel call lies on these paths." else "The bank selection and the kernel are stand-ins."
  , caseEntry = address (entry c)
  , caseExit = address sentinel
  , caseRegions = region "code" codeStart ReadExecute (B.take (fromIntegral (codeEnd - codeStart)) (B.drop (fromIntegral codeStart) boot))
      : region "return" sentinel ReadExecute (U.putWord32 0xe12fff1e)
      : region "stack" (stackTop - 0x400) ReadWrite (B.replicate 0x400 0)
      : change c (dataRegion at (U.putWord32 value))
      : [region ("callee-" ++ show at') at' (if at' `elem` [0x6439e0, 0x1f10000] then ReadExecute else ReadWrite) (B.concat (map U.putWord32 rows)) | (at', rows) <- callees c]
      ++ [dataRegion low (B.replicate (fromIntegral (high - low)) 0) | (low, high) <- [(0x89ec00, 0x89ee00), (bank, bankEnd), (0x409c2800, 0x409c2c00)] >>= without at]
  , caseFunctions = [(address codeStart, entry c - codeStart), (address (entry c), codeEnd - entry c)] ++ [(address at', fromIntegral (length rows) * 4) | (at', rows) <- callees c, at' `elem` [0x6439e0, 0x1f10000]]
  , caseInitial = zip [N.R0 .. N.R12] (arguments c ++ drop (length (arguments c)) [0x12340000 ..]) ++ [(N.Sp, stackTop), (N.Lr, sentinel), (N.Cpsr, 0x60000013)]
  , caseExpectedStatus = N.Returned
  , caseExpectedRegisters = [(N.Sp, stackTop)]
  , caseExpectedMemory = []
  , caseIgnoredMemory = []
  , caseCp14Identity = Nothing
  , caseKernel = Just (KernelCase (InstructionLimit 20000) Nothing Nothing Nothing Nothing [] [] Nothing Nothing)
  }
  where
    (at, value) = watched c
    (codeStart, codeEnd) = code c
    address = N.GuestAddress . fromIntegral
    region title low permission bytes = mkRegion (N.RegionId title) (address low) (B.length bytes) permission bytes
    dataRegion low = region ("data-" ++ show low) low ReadWrite
    without hole (low, high) = filter (uncurry (<)) (if low <= hole && hole < high then [(low, hole), (hole + 4, high)] else [(low, high)])

main :: IO ()
main = getArgs >>= \args -> case args of
  [runner, unitBoot, controlBoot, directory] -> judge runner directory "the property service" cases unitBoot controlBoot
  [runner, unitBoot, controlBoot, directory, "menu"] -> judge runner directory "the owned menu" menuCases unitBoot controlBoot
  _ -> H.failH "usage: settings-race-cases RUNNER UNIT_FFBOOT CONTROL_FFBOOT SCRATCH_DIR [menu]"

judge :: FilePath -> FilePath -> String -> [Case] -> FilePath -> FilePath -> IO ()
judge runner directory subject chosen unitBoot controlBoot = do
    [unit, control] <- forM [("unit", unitBoot), ("control", controlBoot)] $ \(title, path) -> do
      boot <- H.readRegular 0x2000000 path
      observed <- writeBatch (directory </> title) (map (spec boot) chosen) >>= loadObservedBatch runner
      forM (zip chosen observed) $ \(c, (_, outcome)) -> do
        unless (N.nativeStatus outcome == N.Returned) $ H.failH (title ++ " " ++ name c ++ " ended with " ++ show (N.nativeStatus outcome))
        putStrLn (title ++ " " ++ name c ++ ": " ++ (if keeps c outcome then "kept" else "lost") ++ ", r0 " ++ show (N.lookupRegister N.R0 outcome) ++ ", shared byte " ++ show (wordAt (shared c) outcome))
        pure (keeps c outcome)
    H.ensure (and unit) (subject ++ " tears a value or loses a neighbour's change")
    H.ensure (not (or control)) "the control image does not fail every case"
