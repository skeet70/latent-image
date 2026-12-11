{-# LANGUAGE OverloadedStrings #-}

-- | persistence-check (enforce|report) ELF OUT_JSON
--
-- Writes every retained device-writer entry with the symbols naming it and the image's references
-- to it (admitted: inside a declared boundary stub nothing references; refused: any other).
-- `enforce` exits 1 when a reference is refused; `report` always exits 0 after writing.
module Main (main) where

import Data.Aeson (Value, object, (.=))
import qualified Data.Aeson as Aeson
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import ArmElf (parseElf)
import Numeric (showHex)
import Replacement.PersistenceCheck
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.IO (hPutStrLn, stderr)

main :: IO ()
main = do
  args <- getArgs
  case args of
    [mode, elfPath, output] | mode `elem` ["enforce", "report"] -> do
      bytes <- B.readFile elfPath
      report <- either (\message -> hPutStrLn stderr ("persistence-check: " ++ message) >> exitFailure) pure (parseElf bytes >>= checkImage)
      BL.writeFile output (Aeson.encode (render elfPath report))
      mapM_ (hPutStrLn stderr) (summary report)
      if mode == "enforce" && reportFailed report then exitFailure else pure ()
    _ -> hPutStrLn stderr "usage: persistence-check (enforce|report) ELF OUT_JSON" >> exitFailure

hex :: (Integral a, Show a) => a -> String
hex value = "0x" ++ showHex value ""

render :: FilePath -> Report -> Value
render elfPath report = object
  [ "image" .= elfPath
  , "failed" .= reportFailed report
  , "writers" .= map finding (reportFindings report)
  , "live_stubs" .= [object ["stub" .= name, "references" .= map reference refs] | (name, refs) <- reportLiveStubs report]
  , "guards" .= [object ["entry" .= hex entry, "refuser" .= name, "refuser_address" .= fmap hex linked] | (entry, name, linked) <- reportGuards report]
  , "missing_guards" .= missingGuards report
  , "backup_admitted" .= fmap (map (\(key, value, mode, lr) -> object ["key" .= hex key, "value" .= hex value, "mode" .= mode, "caller_lr" .= hex lr])) (reportBackupAdmitted report)
  , "backup_admissions_exact" .= backupAdmissionsExact report
  ]
 where
  finding f = object
    [ "entry" .= hex (writerEntry (findingWriter f))
    , "name" .= writerName (findingWriter f)
    , "class" .= show (writerClass (findingWriter f))
    , "evidence" .= writerEvidence (findingWriter f)
    , "symbols" .= findingSymbols f
    , "admitted" .= map reference (findingAdmitted f)
    , "refused" .= map reference (findingRefused f)
    ]
  reference r = object ["site" .= hex (referenceSite r), "kind" .= show (referenceKind r), "holder" .= referenceHolder r]

summary :: Report -> [String]
summary report =
  [ writerName (findingWriter f) ++ " " ++ hex (writerEntry (findingWriter f)) ++ ": " ++ verdict
    ++ concat [" " ++ hex (referenceSite r) ++ "/" ++ show (referenceKind r) ++ maybe "" ("@" ++) (referenceHolder r) | r <- findingRefused f ++ findingAdmitted f]
  | f <- reportFindings report
  , let verdict | not (null (findingRefused f)) = "REFUSED"
                | not (null (findingAdmitted f)) = "admitted"
                | otherwise = "none"
  , not (null (findingRefused f) && null (findingAdmitted f)) ]
  ++ ["live stub " ++ name ++ " <-" ++ concat [" " ++ hex (referenceSite r) ++ maybe "" ("@" ++) (referenceHolder r) | r <- refs] | (name, refs) <- reportLiveStubs report]
