-- | Stock's paths into the operation log's writers, run on an image's own words with configuration item 0x266 at
-- 0xff. The erase entry is the stop address; the program entry is unmapped.
module Main (main) where

import Control.Monad (forM, forM_)
import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.OwnedCase
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import Replacement.RootTask.OperationLog (logGate)
import System.Environment (getArgs)
import System.FilePath ((</>))

data Memory = Words Word32 [Word32] | FromImage Word32 Int

data Path = Path
  { pathName :: String
  , pathEntry :: Word32
  , pathRegisters :: [(N.Register, Word32)]
  , pathCode :: [(Word32, Word32)]  -- ^ the image's code spans beside `commonCode`
  , pathStubs :: [Word32]  -- ^ entries replaced by a return
  , pathMemory :: [Memory]
  , pathResult :: Maybe Word32  -- ^ the path's r0 at its return, where a caller tests it
  }

eraseEntry, latch, stackTop, sentinel :: Word32
eraseEntry = 0x6ab854
latch = 0x167780c
stackTop = 0xa25500
sentinel = 0x32000000

words32 :: [Word32] -> B.ByteString
words32 = B.concat . map U.putWord32

-- | The writers with their gate and tables, the configuration getter, and the loader's fill.
commonCode :: [(Word32, Word32)]
commonCode = [logGate, (0xed468c, 0xed485c), (0xed485c, 0xed4a70), (0xed4a70, 0xed4a8c), (0xed4a8c, 0xed4a9c), (0xed4b14, 0xed4d30), (0x69f8fc, 0x69f920), (0x43550, 0x4357c)]

paths :: [Path]
paths =
  -- 0x69cc6c is the exception hook both loaders call, with the class in r0 and the saved pc in r1.
  [ Path ("fault-class" ++ show class') 0x69cc6c [(N.R0, class'), (N.R1, 0x6d3118)]
      [(0x69cc6c, 0x69cd58), (0x4357c, 0x435ac), (0x721b04, 0x721b40)] [0x726658]
      [FromImage 0x774a80 16, FromImage 0x781948 24, Words 0x89f794 [0xed4a8c]] Nothing
  | class' <- [1 .. 4] ]
    ++ [ Path "keys-s1" 0x6a2d7c [(N.R0, 7)] [(0x6a2d7c, 0x6a2e00)] []
           [Words 0x9737b0 [keyStates, keyStates + 4], Words keyStates [1, 1], Words 0x940acc [0xed4a70]] (Just 1)
       , Path "switch-off" 0xd0b730 [] [(0xd0b730, 0xd0b754), (0xdb550c, 0xdb5520), (0xed4a9c, 0xed4abc), (0x73ac0c, 0x73ac2c)] [0x7280a0]
           [Words 0x9134f8 [0, 0]] Nothing ]
    ++ [ Path name 0xd0c954 [] [(0xd0c954, 0xd0ca00)] [] [Words 0x944580 [event], Words 0x96b474 [0]] (Just 0)
       | (name, event) <- [("event-91b", 0x91b), ("event-a81", 0xa81)] ]
    ++ [ Path ("class-" ++ show class') 0xed485c [(N.R0, class')] [] [] [] Nothing
       | class' <- [1, 2, 3, 4, 6, 7, 8, 0x20, 0x40, 0x80, 0xa0, 0xc0] ]
  where
    keyStates = 0xa26000

spec :: B.ByteString -> N.RunnerStatus -> Path -> CaseSpec
spec image status path = CaseSpec
  { caseId = pathName path
  , caseProvenance = "Words of the staged FFBOOT from a stock path's entry to the operation-log erase"
  , caseExclusion = "The console append and the record append return at once; no NAND request executes."
  , caseEntry = addr (pathEntry path)
  , caseExit = addr sentinel
  , caseRegions = code
      ++ [ region ("data-" ++ show at) at ReadOnly bytes | (at, bytes) <- map memory (pathMemory path) ++ [(0x96ca50, words32 [0x41acd800]), (0x41acda64, B.pack [0, 0, 0xff, 5])] ]
      ++ [ region "latch" latch ReadWrite (words32 [0]), region "stack" 0xa24a00 ReadWrite (B.replicate (fromIntegral stackTop - 0xa24a00) 0) ]
  , caseFunctions = [(addr at, fromIntegral (B.length bytes)) | (at, bytes) <- functions]
  , caseInitial = initial
  , caseExpectedStatus = status
  , caseExpectedRegisters = case status of
      N.StopAddress -> [(N.Pc, eraseEntry)]
      _ -> (N.Sp, stackTop) : [(N.R0, value) | Just value <- [pathResult path]]
  , caseExpectedMemory = [(N.RegionId "latch", words32 [if status == N.StopAddress then 1 else 0])]
  , caseIgnoredMemory = []
  , caseCp14Identity = Nothing
  , caseKernel = Just (KernelCase (InstructionLimit 4000) (Just (addr eraseEntry)) Nothing Nothing Nothing [] [] Nothing Nothing)
  }
  where
    addr = N.GuestAddress . fromIntegral
    region name at permission bytes = mkRegion (N.RegionId name) (addr at) (B.length bytes) permission bytes
    section (low, high) = (low, B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) image))
    memory (Words at values) = (at, words32 values)
    memory (FromImage at size) = section (at, at + fromIntegral size)
    returning = words32 [0xe12fff1e]
    functions = map section (commonCode ++ pathCode path) ++ [(at, returning) | at <- eraseEntry : pathStubs path]
    code = [region ("code-" ++ show at) at ReadExecute bytes | (at, bytes) <- (sentinel, returning) : functions]
    initial = [ (register, maybe filler id (lookup register given))
              | (index, register) <- zip [0 ..] [N.R0 .. N.R12], let filler = 0x12340000 + index ]
      ++ [(N.Sp, stackTop), (N.Lr, sentinel), (N.Cpsr, 0x60000013)]
    given = pathRegisters path

staysClosed :: Path -> N.NativeObservation -> Bool
staysClosed path outcome = N.nativeStatus outcome == N.Returned
  && N.lookupRegister N.Sp outcome == Just stackTop
  && maybe True (\value -> N.lookupRegister N.R0 outcome == Just value) (pathResult path)
  && lookup (N.RegionId "latch") (N.nativeMemory outcome) == Just (words32 [0])

reachesErase :: N.NativeObservation -> Bool
reachesErase outcome = N.nativeStatus outcome == N.StopAddress && N.lookupRegister N.Pc outcome == Just eraseEntry

main :: IO ()
main = getArgs >>= \args -> case args of
  [runner, openBoot, closedBoot, directory] -> do
    let observe name status boot = do
          image <- H.readRegular 0x2000000 boot
          observed <- writeBatch (directory </> name) (map (spec image status) paths) >>= loadObservedBatch runner
          H.ensure (map fst observed == map (CaseId . pathName) paths) "the batch's case order differs"
          pure (zip paths (map snd observed))
    before <- observe "open" N.StopAddress openBoot
    after <- observe "closed" N.Returned closedBoot
    verdicts <- forM (zip before after) $ \((path, open), (_, closed)) -> do
      let ok = reachesErase open && not (staysClosed path open) && staysClosed path closed
      putStrLn (pathName path ++ ": unpatched " ++ (if reachesErase open then "reaches the erase" else show (N.nativeStatus open))
        ++ ", patched " ++ (if staysClosed path closed then "returns, latch clear" else show (N.nativeStatus closed)))
      pure (pathName path, ok)
    forM_ [name | (name, False) <- verdicts] $ \name -> putStrLn ("FAIL " ++ name)
    H.ensure (all snd verdicts) "an operation-log path differs"
    putStrLn ("operation-log cases: " ++ show (length verdicts) ++ " paths pass")
  _ -> H.failH "usage: log-closed-cases RUNNER UNPATCHED_FFBOOT PATCHED_FFBOOT SCRATCH_DIR"
