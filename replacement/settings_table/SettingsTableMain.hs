-- | `settings-table rust TABLE OUTPUT` writes the table as Rust. `settings-table check TABLE IMAGE4 MANIFEST` compares it
-- with the canonical image 4 and the settings manifest that `//replacement/media_permit:settings-manifest` makes of it.
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (eitherDecodeStrict')
import qualified Data.ByteString as B
import Replacement.ModalRuntime.MenuTables (image4)
import SettingsTable
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.IO (hPutStrLn, stderr)

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    ["rust", table, output] -> writeFile output . render =<< load table
    ["check", table, image, manifest] -> do
      settings <- load table
      stock <- image4 <$> B.readFile image
      records <- either stop pure . eitherDecodeStrict' =<< B.readFile manifest
      let differences = checkImage stock records settings
      mapM_ (hPutStrLn stderr) differences
      unless (null differences) exitFailure
      putStrLn ("PASS " ++ show (length (tableSettings settings)) ++ " settings agree with image 4")
    _ -> stop "usage: settings-table (rust TABLE OUTPUT | check TABLE IMAGE4 MANIFEST)"
  where
    load path = either stop pure . parseTable =<< B.readFile path
    stop reason = hPutStrLn stderr reason >> exitFailure
