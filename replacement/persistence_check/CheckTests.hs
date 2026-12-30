-- | persistence-check-tests REFUSED STUB_CALL LINKER_SYMBOL LITERAL VENEER: five linked controls, each adding one
-- reference shape, are judged as expected.
module Main (main) where

import ArmElf (parseElf)
import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.List (isInfixOf)
import Replacement.PersistenceCheck
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.IO (hPutStrLn, stderr)

main :: IO ()
main = do
  args <- getArgs
  case args of
    [refused, stubCall, linkerSymbol, literal, veneer] -> do
      refusedReport <- load refused
      check "refused control passes" (not (reportFailed refusedReport))
      check "refused control admits the dead stub's reference" (any (not . null . findingAdmitted) (reportFindings refusedReport))
      stubReport <- load stubCall
      check "stub-call control fails" (reportFailed stubReport)
      check "stub-call control names the caller" (any ((== "xm1_storage_write") . fst) (reportLiveStubs stubReport))
      symbolReport <- load linkerSymbol
      check "linker-symbol control fails on 0x71141c" (refusedAt 0x0071141c (const True) symbolReport)
      check "linker-symbol control lists the binding" (any (\f -> writerEntry (findingWriter f) == 0x0071141c && "file_service_after_written_close" `elem` findingSymbols f) (reportFindings symbolReport))
      literalReport <- load literal
      check "literal control fails on its word" (refusedAt 0x0071141c (\r -> referenceKind r == LiteralWord && referenceHolder r == Just "XM1_CONTROL_WRITER") literalReport)
      veneerReport <- load veneer
      check "veneer control fails on the linker thunk" (refusedAt 0x0071141c (\r -> referenceKind r == MovPair && maybe False ("Thunk" `isInfixOf`) (referenceHolder r)) veneerReport)
    _ -> hPutStrLn stderr "usage: persistence-check-tests REFUSED STUB_CALL LINKER_SYMBOL LITERAL VENEER" >> exitFailure
 where
  refusedAt entry predicate report = any (\f -> writerEntry (findingWriter f) == entry && any predicate (findingRefused f)) (reportFindings report)

load :: FilePath -> IO Report
load path = do
  bytes <- B.readFile path
  either (\message -> failWith (path ++ ": " ++ message)) pure (parseElf bytes >>= checkImage)

check :: String -> Bool -> IO ()
check label ok = unless ok (failWith label)

failWith :: String -> IO a
failWith message = hPutStrLn stderr ("FAIL " ++ message) >> exitFailure
